use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;

use anyhow::{anyhow, Context};
use chrono::Utc;
use uuid::Uuid;
use windows::Win32::Foundation::{HWND, RECT, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationLegacyIAccessiblePattern,
    IUIAutomationTextPattern, IUIAutomationTreeWalker, IUIAutomationValuePattern,
    UIA_CustomControlTypeId, UIA_DataItemControlTypeId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_GroupControlTypeId, UIA_LegacyIAccessiblePatternId,
    UIA_ListControlTypeId, UIA_PaneControlTypeId, UIA_TextControlTypeId, UIA_TextPatternId,
    UIA_ValuePatternId, UIA_WindowControlTypeId,
};

use crate::models::{ActiveWindowInfo, CapturedConversation, CapturedMessage, WindowBounds};

const MAX_CONTAINER_SCAN_NODES: usize = 350;
const MAX_SUBTREE_SCAN_NODES: usize = 1800;
const MAX_MESSAGE_TEXT_LEN: usize = 2000;

#[derive(Clone)]
struct ContainerCandidate {
    element: IUIAutomationElement,
    rect: RECT,
    control_type: i32,
    depth: usize,
}

#[derive(Clone)]
struct NativeTextCandidate {
    speaker: String,
    text: String,
    confidence: f32,
    rect: RECT,
    source: &'static str,
    control_type: i32,
}

struct NativeCaptureResult {
    messages: Vec<NativeTextCandidate>,
    container_control_type: i32,
    container_rect: RECT,
    scanned_nodes: usize,
}

struct ComApartment {
    should_uninitialize: bool,
}

impl ComApartment {
    fn initialize() -> anyhow::Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninitialize: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninitialize: false,
            })
        } else {
            hr.ok().context("failed to initialize COM apartment")?;
            unreachable!()
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.should_uninitialize {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

pub async fn capture(active_window: &ActiveWindowInfo) -> anyhow::Result<CapturedConversation> {
    let active_window = active_window.clone();
    tokio::task::spawn_blocking(move || capture_sync(&active_window))
        .await
        .context("native accessibility capture task failed")?
}

fn capture_sync(active_window: &ActiveWindowInfo) -> anyhow::Result<CapturedConversation> {
    let _apartment = ComApartment::initialize()?;
    let hwnd = parse_hwnd(&active_window.window_id)?;

    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .context("failed to create UIAutomation client")?;

    let root = unsafe { automation.ElementFromHandle(hwnd) }
        .context("failed to get UIAutomation element from active window handle")?;
    let root_name =
        bstr_to_string(unsafe { root.CurrentName() }.ok()).unwrap_or_else(|| "<empty>".into());
    let identity_texts = build_identity_texts(active_window, &root_name);
    let walker = control_view_walker(&automation)?;
    let containers = scan_container_candidates(&walker, &root, &active_window.bounds)?;

    let mut best: Option<NativeCaptureResult> = None;
    for container in containers {
        let (messages, scanned_nodes) = collect_messages_from_subtree(
            &walker,
            &container.element,
            &active_window.bounds,
            &identity_texts,
        )?;
        let result = NativeCaptureResult {
            messages,
            container_control_type: container.control_type,
            container_rect: container.rect,
            scanned_nodes,
        };

        let result_score = score_capture_result(&result);
        let best_score = best.as_ref().map(score_capture_result).unwrap_or(f32::MIN);
        if result_score > best_score {
            best = Some(result);
        }
    }

    let mut result = best.ok_or_else(|| anyhow!("no UIAutomation container candidates found"))?;
    result.messages = normalize_candidates(result.messages, &identity_texts);
    if !is_native_result_usable(&result.messages) {
        return Err(anyhow!(
            "native accessibility found no reliable message text in the selected container"
        ));
    }

    let messages = result
        .messages
        .into_iter()
        .enumerate()
        .map(|(index, item)| CapturedMessage {
            id: Uuid::new_v4().to_string(),
            speaker: item.speaker,
            text: item.text,
            order: index + 1,
            source_confidence: item.confidence.clamp(0.0, 1.0),
        })
        .collect::<Vec<_>>();

    let latest_message_from_other = messages
        .iter()
        .rev()
        .find(|message| message.speaker == "other")
        .map(|message| message.text.clone());

    let confidence = messages
        .iter()
        .map(|message| message.source_confidence)
        .sum::<f32>()
        / messages.len() as f32;

    Ok(CapturedConversation {
        session_key: format!("{}::{}", active_window.app_name, active_window.title),
        window_id: active_window.window_id.clone(),
        window_title: active_window.title.clone(),
        app_name: active_window.app_name.clone(),
        capture_method: "native_accessibility".into(),
        confidence,
        messages,
        latest_message_from_other,
        warnings: vec![
            "Native accessibility capture used Windows UIAutomation patterns before OCR."
                .to_string(),
            format!(
                "Selected {} container at [{}, {}, {}, {}], scanned {} nodes.",
                control_type_name(result.container_control_type),
                result.container_rect.left,
                result.container_rect.top,
                result.container_rect.right,
                result.container_rect.bottom,
                result.scanned_nodes
            ),
            format!("Window automation name: {}", root_name),
        ],
        captured_at: Utc::now(),
    })
}

fn control_view_walker(automation: &IUIAutomation) -> anyhow::Result<IUIAutomationTreeWalker> {
    let condition = unsafe { automation.ControlViewCondition() }
        .context("failed to get UIAutomation control-view condition")?;
    unsafe { automation.CreateTreeWalker(&condition) }
        .context("failed to create UIAutomation tree walker")
}

fn scan_container_candidates(
    walker: &IUIAutomationTreeWalker,
    root: &IUIAutomationElement,
    window_bounds: &WindowBounds,
) -> anyhow::Result<Vec<ContainerCandidate>> {
    let mut queue = VecDeque::from([(root.clone(), 0usize)]);
    let mut candidates = Vec::new();
    let mut visited = 0usize;

    while let Some((element, depth)) = queue.pop_front() {
        visited += 1;
        if visited > MAX_CONTAINER_SCAN_NODES {
            break;
        }

        if let Some(candidate) = inspect_container_candidate(&element, depth, window_bounds) {
            candidates.push(candidate);
        }

        enqueue_children(walker, &element, depth, &mut queue);
    }

    if candidates.is_empty() {
        let rect = unsafe { root.CurrentBoundingRectangle() }.unwrap_or_default();
        let control_type = unsafe { root.CurrentControlType() }
            .map(|value| value.0)
            .unwrap_or(UIA_WindowControlTypeId.0);
        candidates.push(ContainerCandidate {
            element: root.clone(),
            rect,
            control_type,
            depth: 0,
        });
    }

    candidates.sort_by(|a, b| {
        score_container(b, window_bounds)
            .partial_cmp(&score_container(a, window_bounds))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    candidates.truncate(16);
    Ok(candidates)
}

fn inspect_container_candidate(
    element: &IUIAutomationElement,
    depth: usize,
    window_bounds: &WindowBounds,
) -> Option<ContainerCandidate> {
    let control_type = unsafe { element.CurrentControlType().ok()? }.0;
    if !is_container_type(control_type) {
        return None;
    }

    let rect = unsafe { element.CurrentBoundingRectangle().ok()? };
    if !rect_has_area(rect) || !intersects_window(rect, window_bounds) {
        return None;
    }

    Some(ContainerCandidate {
        element: element.clone(),
        rect,
        control_type,
        depth,
    })
}

fn collect_messages_from_subtree(
    walker: &IUIAutomationTreeWalker,
    container: &IUIAutomationElement,
    window_bounds: &WindowBounds,
    identity_texts: &[String],
) -> anyhow::Result<(Vec<NativeTextCandidate>, usize)> {
    let mut queue = VecDeque::from([(container.clone(), 0usize)]);
    let mut items = Vec::new();
    let mut visited = 0usize;

    while let Some((element, depth)) = queue.pop_front() {
        visited += 1;
        if visited > MAX_SUBTREE_SCAN_NODES {
            break;
        }

        if let Some(mut item) = extract_candidate_text(&element, window_bounds, identity_texts) {
            if item.confidence > 0.0 {
                item.confidence = (item.confidence - (depth as f32 * 0.005)).clamp(0.35, 0.95);
            }
            items.push(item);
        }

        enqueue_children(walker, &element, depth, &mut queue);
    }

    Ok((items, visited))
}

fn enqueue_children(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    queue: &mut VecDeque<(IUIAutomationElement, usize)>,
) {
    let mut child = unsafe { walker.GetFirstChildElement(element) }.ok();
    while let Some(current) = child {
        queue.push_back((current.clone(), depth + 1));
        child = unsafe { walker.GetNextSiblingElement(&current) }.ok();
    }
}

fn extract_candidate_text(
    element: &IUIAutomationElement,
    window_bounds: &WindowBounds,
    identity_texts: &[String],
) -> Option<NativeTextCandidate> {
    let rect = unsafe { element.CurrentBoundingRectangle().ok()? };
    if !rect_has_area(rect) || !is_in_chat_region(rect, window_bounds) {
        return None;
    }

    let control_type = unsafe { element.CurrentControlType().ok() }
        .map(|value| value.0)
        .unwrap_or(0);
    if !is_text_like_control(control_type) && !has_readable_pattern(element) {
        return None;
    }

    let mut texts = Vec::new();
    push_text_source(
        &mut texts,
        extract_text_pattern(element),
        "text_pattern",
        0.9,
    );
    push_text_source(
        &mut texts,
        extract_value_pattern(element),
        "value_pattern",
        0.78,
    );
    push_text_source(
        &mut texts,
        extract_legacy_pattern(element),
        "legacy_iaccessible",
        0.7,
    );
    if can_use_name_as_message_text(control_type) {
        push_text_source(
            &mut texts,
            bstr_to_string(unsafe { element.CurrentName() }.ok()),
            "name",
            0.62,
        );
    }

    let (text, source, confidence) = texts
        .into_iter()
        .filter(|(text, _, _)| is_plausible_message_text(text, identity_texts))
        .max_by(|a, b| {
            score_text_source(a)
                .partial_cmp(&score_text_source(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })?;

    Some(NativeTextCandidate {
        speaker: infer_speaker(rect, window_bounds).to_string(),
        text,
        confidence,
        rect,
        source,
        control_type,
    })
}

fn push_text_source(
    texts: &mut Vec<(String, &'static str, f32)>,
    text: Option<String>,
    source: &'static str,
    confidence: f32,
) {
    if let Some(text) = text {
        let normalized = normalize_text(&text);
        if !normalized.is_empty() {
            texts.push((normalized, source, confidence));
        }
    }
}

fn extract_text_pattern(element: &IUIAutomationElement) -> Option<String> {
    let pattern: IUIAutomationTextPattern =
        unsafe { element.GetCurrentPatternAs(UIA_TextPatternId) }.ok()?;
    let range = unsafe { pattern.DocumentRange() }.ok()?;
    bstr_to_string(unsafe { range.GetText(MAX_MESSAGE_TEXT_LEN as i32) }.ok())
}

fn extract_value_pattern(element: &IUIAutomationElement) -> Option<String> {
    let pattern: IUIAutomationValuePattern =
        unsafe { element.GetCurrentPatternAs(UIA_ValuePatternId) }.ok()?;
    bstr_to_string(unsafe { pattern.CurrentValue() }.ok())
}

fn extract_legacy_pattern(element: &IUIAutomationElement) -> Option<String> {
    let pattern: IUIAutomationLegacyIAccessiblePattern =
        unsafe { element.GetCurrentPatternAs(UIA_LegacyIAccessiblePatternId) }.ok()?;

    [
        bstr_to_string(unsafe { pattern.CurrentValue() }.ok()),
        bstr_to_string(unsafe { pattern.CurrentName() }.ok()),
        bstr_to_string(unsafe { pattern.CurrentDescription() }.ok()),
    ]
    .into_iter()
    .flatten()
    .map(|text| normalize_text(&text))
    .find(|text| is_plausible_message_text(text, &[]))
}

fn has_readable_pattern(element: &IUIAutomationElement) -> bool {
    unsafe { element.GetCurrentPattern(UIA_TextPatternId) }.is_ok()
        || unsafe { element.GetCurrentPattern(UIA_ValuePatternId) }.is_ok()
        || unsafe { element.GetCurrentPattern(UIA_LegacyIAccessiblePatternId) }.is_ok()
}

fn normalize_candidates(
    mut candidates: Vec<NativeTextCandidate>,
    identity_texts: &[String],
) -> Vec<NativeTextCandidate> {
    candidates.sort_by(|a, b| {
        a.rect
            .top
            .cmp(&b.rect.top)
            .then_with(|| a.rect.left.cmp(&b.rect.left))
            .then_with(|| {
                b.confidence
                    .partial_cmp(&a.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let mut seen = HashSet::new();
    let mut deduped = Vec::new();
    for candidate in candidates {
        let key = format!(
            "{}::{}::{}::{}",
            candidate.speaker,
            candidate.text,
            candidate.rect.top / 6,
            candidate.rect.left / 6
        );
        if seen.insert(key) {
            deduped.push(candidate);
        }
    }

    let mut merged: Vec<NativeTextCandidate> = Vec::new();
    for candidate in deduped {
        if let Some(last) = merged.last_mut() {
            if should_merge_lines(last, &candidate) {
                last.text = merge_text_lines(&last.text, &candidate.text);
                last.confidence = ((last.confidence + candidate.confidence) / 2.0).clamp(0.0, 1.0);
                last.rect = union_rect(last.rect, candidate.rect);
                continue;
            }
        }
        merged.push(candidate);
    }

    merged
        .into_iter()
        .filter(|candidate| is_plausible_message_text(&candidate.text, identity_texts))
        .collect()
}

fn should_merge_lines(previous: &NativeTextCandidate, current: &NativeTextCandidate) -> bool {
    if previous.speaker != current.speaker {
        return false;
    }
    if previous.source != current.source && previous.source == "text_pattern" {
        return false;
    }
    if previous.control_type != current.control_type {
        return false;
    }

    let vertical_gap = current.rect.top - previous.rect.bottom;
    if !(0..=22).contains(&vertical_gap) {
        return false;
    }

    (previous.rect.left - current.rect.left).abs() <= 48
}

fn merge_text_lines(left: &str, right: &str) -> String {
    let left = left.trim();
    let right = right.trim();
    if left.ends_with(['，', '。', '！', '？', ',', '.', '!', '?', ':', '：']) {
        format!("{}{}", left, right)
    } else {
        format!("{} {}", left, right)
    }
}

fn score_capture_result(result: &NativeCaptureResult) -> f32 {
    let message_score = result.messages.len() as f32 * 20.0;
    let confidence_score = result
        .messages
        .iter()
        .map(|item| item.confidence)
        .sum::<f32>()
        * 8.0;
    let container_bonus = match result.container_control_type {
        value if value == UIA_ListControlTypeId.0 => 30.0,
        value if value == UIA_DocumentControlTypeId.0 => 28.0,
        value if value == UIA_PaneControlTypeId.0 => 15.0,
        value if value == UIA_CustomControlTypeId.0 => 12.0,
        _ => 0.0,
    };
    message_score + confidence_score + container_bonus
}

fn score_container(candidate: &ContainerCandidate, window_bounds: &WindowBounds) -> f32 {
    let rect = candidate.rect;
    let window_width = (window_bounds.right - window_bounds.left).max(1) as f32;
    let window_height = (window_bounds.bottom - window_bounds.top).max(1) as f32;
    let width = (rect.right - rect.left).max(0) as f32;
    let height = (rect.bottom - rect.top).max(0) as f32;
    let center_x = ((rect.left + rect.right) / 2 - window_bounds.left) as f32 / window_width;
    let center_y = ((rect.top + rect.bottom) / 2 - window_bounds.top) as f32 / window_height;

    let type_bonus = match candidate.control_type {
        value if value == UIA_ListControlTypeId.0 => 40.0,
        value if value == UIA_DocumentControlTypeId.0 => 35.0,
        value if value == UIA_PaneControlTypeId.0 => 20.0,
        value if value == UIA_CustomControlTypeId.0 => 18.0,
        value if value == UIA_GroupControlTypeId.0 => 8.0,
        _ => 0.0,
    };
    let area_score = ((width / window_width) * (height / window_height) * 35.0).clamp(0.0, 35.0);
    let centrality = (1.0 - (center_x - 0.58).abs()).max(0.0) * 10.0
        + (1.0 - (center_y - 0.48).abs()).max(0.0) * 10.0;
    let depth_penalty = candidate.depth as f32 * 0.7;

    type_bonus + area_score + centrality - depth_penalty
}

fn score_text_source(item: &(String, &'static str, f32)) -> f32 {
    let len = item.0.chars().count().min(120) as f32;
    item.2 * 100.0 + len
}

fn is_container_type(control_type: i32) -> bool {
    matches!(
        control_type,
        value if value == UIA_ListControlTypeId.0
            || value == UIA_DocumentControlTypeId.0
            || value == UIA_PaneControlTypeId.0
            || value == UIA_CustomControlTypeId.0
            || value == UIA_GroupControlTypeId.0
            || value == UIA_WindowControlTypeId.0
    )
}

fn is_text_like_control(control_type: i32) -> bool {
    matches!(
        control_type,
        value if value == UIA_TextControlTypeId.0
            || value == UIA_EditControlTypeId.0
            || value == UIA_DocumentControlTypeId.0
            || value == UIA_DataItemControlTypeId.0
            || value == UIA_CustomControlTypeId.0
            || value == UIA_ListControlTypeId.0
    )
}

fn can_use_name_as_message_text(control_type: i32) -> bool {
    matches!(
        control_type,
        value if value == UIA_TextControlTypeId.0
            || value == UIA_EditControlTypeId.0
            || value == UIA_DataItemControlTypeId.0
            || value == UIA_CustomControlTypeId.0
    )
}

fn is_native_result_usable(messages: &[NativeTextCandidate]) -> bool {
    if messages.is_empty() {
        return false;
    }

    if messages.len() >= 2 {
        return true;
    }

    let only = &messages[0];
    only.source != "name" && only.speaker != "unknown" && only.text.chars().count() >= 4
}

fn is_plausible_message_text(text: &str, identity_texts: &[String]) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() < 2 || trimmed.chars().count() > 1200 {
        return false;
    }

    let normalized = normalize_text(trimmed);
    if identity_texts
        .iter()
        .any(|identity| identity == &normalized)
    {
        return false;
    }

    let blocked = [
        "Search",
        "Find",
        "Emoji",
        "Send",
        "Voice",
        "Video",
        "More",
        "Group Notice",
        "Chat Settings",
        "Pin",
        "Screenshot",
        "Message History",
        "File",
        "Image",
        "Member",
        "Input",
        "Recall",
        "Forward",
        "QQ",
        "Tencent QQ",
        "Message",
        "Online",
        "Offline",
        "发送",
        "表情",
        "语音",
        "视频",
        "更多",
        "聊天设置",
        "消息记录",
        "文件",
        "图片",
        "成员",
    ];
    if blocked.iter().any(|item| trimmed == *item) {
        return false;
    }

    let total = trimmed.chars().count() as f32;
    let useful = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || is_cjk(*c))
        .count() as f32;
    let symbols = trimmed
        .chars()
        .filter(|c| !c.is_ascii_alphanumeric() && !is_cjk(*c) && !c.is_whitespace())
        .count() as f32;

    useful > 0.0 && symbols / total <= 0.55
}

fn build_identity_texts(active_window: &ActiveWindowInfo, root_name: &str) -> Vec<String> {
    [
        active_window.title.as_str(),
        active_window.app_name.as_str(),
        root_name,
        "WeChat",
        "微信",
    ]
    .into_iter()
    .map(normalize_text)
    .filter(|text| !text.is_empty())
    .collect()
}

fn normalize_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn infer_speaker(rect: RECT, window_bounds: &WindowBounds) -> &'static str {
    let window_mid = window_bounds.left + ((window_bounds.right - window_bounds.left) / 2);
    if rect.left >= window_mid - 40 {
        "self"
    } else if rect.right <= window_mid + 40 {
        "other"
    } else {
        "unknown"
    }
}

fn is_in_chat_region(rect: RECT, window_bounds: &WindowBounds) -> bool {
    let window_width = window_bounds.right - window_bounds.left;
    let window_height = window_bounds.bottom - window_bounds.top;
    if window_width <= 0 || window_height <= 0 {
        return true;
    }

    let center_x = ((rect.left + rect.right) / 2) - window_bounds.left;
    let center_y = ((rect.top + rect.bottom) / 2) - window_bounds.top;

    if window_width > 760
        && (center_x < (window_width as f32 * 0.22) as i32
            || center_x > (window_width as f32 * 0.90) as i32)
    {
        return false;
    }
    if window_height > 420
        && (center_y < (window_height as f32 * 0.08) as i32
            || center_y > (window_height as f32 * 0.88) as i32)
    {
        return false;
    }

    true
}

fn intersects_window(rect: RECT, window_bounds: &WindowBounds) -> bool {
    rect.right > window_bounds.left
        && rect.left < window_bounds.right
        && rect.bottom > window_bounds.top
        && rect.top < window_bounds.bottom
}

fn rect_has_area(rect: RECT) -> bool {
    rect.right > rect.left && rect.bottom > rect.top
}

fn union_rect(left: RECT, right: RECT) -> RECT {
    RECT {
        left: left.left.min(right.left),
        top: left.top.min(right.top),
        right: left.right.max(right.right),
        bottom: left.bottom.max(right.bottom),
    }
}

fn bstr_to_string(value: Option<windows::core::BSTR>) -> Option<String> {
    value
        .map(|text| text.to_string())
        .map(|text| normalize_text(&text))
        .filter(|text| !text.is_empty())
}

fn parse_hwnd(window_id: &str) -> anyhow::Result<HWND> {
    let raw = window_id.trim();
    let value = if let Some(hex) = raw.strip_prefix("0x") {
        usize::from_str_radix(hex, 16)
    } else {
        raw.parse::<usize>()
    }
    .with_context(|| format!("failed to parse active window handle: {}", window_id))?;

    if value == 0 {
        return Err(anyhow!("active window handle is null"));
    }

    Ok(HWND(value as *mut c_void))
}

fn control_type_name(control_type: i32) -> &'static str {
    match control_type {
        value if value == UIA_ListControlTypeId.0 => "List",
        value if value == UIA_DocumentControlTypeId.0 => "Document",
        value if value == UIA_PaneControlTypeId.0 => "Pane",
        value if value == UIA_CustomControlTypeId.0 => "Custom",
        value if value == UIA_GroupControlTypeId.0 => "Group",
        value if value == UIA_WindowControlTypeId.0 => "Window",
        _ => "Unknown",
    }
}

fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
        || ('\u{3400}'..='\u{4dbf}').contains(&c)
        || ('\u{3040}'..='\u{30ff}').contains(&c)
        || ('\u{ac00}'..='\u{d7af}').contains(&c)
}
