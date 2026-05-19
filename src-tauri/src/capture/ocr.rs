use anyhow::{anyhow, Context};
use chrono::Utc;
use serde::Deserialize;
use tokio::process::Command;
use tokio::time::{timeout, Duration};
use uuid::Uuid;

use crate::models::{ActiveWindowInfo, CapturedConversation, CapturedMessage};

#[derive(Debug, Deserialize)]
struct OcrPayload {
    warnings: Vec<String>,
    messages: Vec<OcrMessage>,
}

#[derive(Debug, Deserialize)]
struct OcrMessage {
    speaker: String,
    text: String,
    confidence: f32,
    left: Option<f32>,
    top: Option<f32>,
    right: Option<f32>,
    bottom: Option<f32>,
}

pub async fn capture(active_window: &ActiveWindowInfo) -> anyhow::Result<CapturedConversation> {
    let script_path = resolve_script_path("capture_ocr.ps1")?;

    let output_future = Command::new("powershell")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(script_path)
        .arg("-WindowTitle")
        .arg(&active_window.title)
        .arg("-Left")
        .arg(active_window.bounds.left.to_string())
        .arg("-Top")
        .arg(active_window.bounds.top.to_string())
        .arg("-Right")
        .arg(active_window.bounds.right.to_string())
        .arg("-Bottom")
        .arg(active_window.bounds.bottom.to_string())
        .output();

    let output = match timeout(Duration::from_secs(35), output_future).await {
        Ok(result) => result.context("failed to execute OCR capture script")?,
        Err(_) => return Err(anyhow!("ocr capture timed out after 35 seconds")),
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(anyhow!("ocr capture failed: {}", detail));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let payload = parse_ocr_payload(&stdout).with_context(|| {
        format!(
            "failed to parse OCR capture payload; stdout: {}; stderr: {}",
            summarize_output(&stdout),
            summarize_output(&stderr)
        )
    })?;
    if payload.messages.is_empty() {
        return Err(anyhow!("ocr provider returned no messages"));
    }

    let messages = normalize_ocr_messages(payload.messages);

    let latest_message_from_other = messages
        .iter()
        .rev()
        .find(|message| message.speaker == "other")
        .map(|message| message.text.clone());

    Ok(CapturedConversation {
        session_key: format!("{}::{}", active_window.app_name, active_window.title),
        window_id: active_window.window_id.clone(),
        window_title: active_window.title.clone(),
        app_name: active_window.app_name.clone(),
        capture_method: "ocr".into(),
        confidence: 0.45,
        messages,
        latest_message_from_other,
        warnings: payload.warnings,
        captured_at: Utc::now(),
    })
}

fn parse_ocr_payload(stdout: &str) -> anyhow::Result<OcrPayload> {
    if let Ok(payload) = serde_json::from_str::<OcrPayload>(stdout.trim()) {
        return Ok(payload);
    }

    for (index, _) in stdout.match_indices('{') {
        let candidate = &stdout[index..];
        let mut deserializer = serde_json::Deserializer::from_str(candidate);
        if let Ok(payload) = OcrPayload::deserialize(&mut deserializer) {
            return Ok(payload);
        }
    }

    Err(anyhow!("no OCR JSON object found in script output"))
}

fn summarize_output(output: &str) -> String {
    let normalized = output.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= 500 {
        return normalized;
    }

    normalized.chars().take(500).collect::<String>() + "..."
}

fn normalize_ocr_messages(messages: Vec<OcrMessage>) -> Vec<CapturedMessage> {
    let mut candidates = messages
        .into_iter()
        .filter_map(|message| {
            let text = normalize_text(&message.text);
            if !is_useful_ocr_text(&text) {
                return None;
            }

            Some(OcrMessage {
                text,
                speaker: normalize_speaker(&message.speaker).to_string(),
                confidence: message.confidence.clamp(0.0, 1.0),
                left: message.left,
                top: message.top,
                right: message.right,
                bottom: message.bottom,
            })
        })
        .collect::<Vec<_>>();

    candidates.sort_by(|a, b| {
        a.top
            .unwrap_or(0.0)
            .partial_cmp(&b.top.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.left
                    .unwrap_or(0.0)
                    .partial_cmp(&b.left.unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let mut merged: Vec<OcrMessage> = Vec::new();
    for candidate in candidates {
        if let Some(last) = merged.last_mut() {
            if should_merge_ocr_lines(last, &candidate) {
                last.text = merge_text_lines(&last.text, &candidate.text);
                last.confidence = ((last.confidence + candidate.confidence) / 2.0).clamp(0.0, 1.0);
                last.left = min_opt(last.left, candidate.left);
                last.top = min_opt(last.top, candidate.top);
                last.right = max_opt(last.right, candidate.right);
                last.bottom = max_opt(last.bottom, candidate.bottom);
                continue;
            }
        }
        merged.push(candidate);
    }

    merged
        .into_iter()
        .enumerate()
        .map(|(index, message)| CapturedMessage {
            id: Uuid::new_v4().to_string(),
            speaker: message.speaker,
            text: message.text,
            order: index + 1,
            source_confidence: message.confidence.clamp(0.0, 1.0),
        })
        .collect()
}

fn normalize_speaker(raw: &str) -> &str {
    match raw {
        "self" => "self",
        "other" => "other",
        _ => "unknown",
    }
}

fn normalize_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_useful_ocr_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() < 2 {
        return false;
    }

    let total = trimmed.chars().count() as f32;
    let digits = trimmed.chars().filter(|c| c.is_ascii_digit()).count() as f32;
    let letters_or_cjk = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphabetic() || is_cjk(*c))
        .count() as f32;
    let replacement = trimmed.matches('\u{fffd}').count() as f32;
    let symbols = trimmed
        .chars()
        .filter(|c| !c.is_ascii_alphanumeric() && !is_cjk(*c) && !c.is_whitespace())
        .count() as f32;

    if replacement > 0.0 {
        return false;
    }
    if letters_or_cjk == 0.0 && digits / total > 0.45 {
        return false;
    }
    if symbols / total > 0.45 {
        return false;
    }

    true
}

fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
        || ('\u{3400}'..='\u{4dbf}').contains(&c)
        || ('\u{3040}'..='\u{30ff}').contains(&c)
        || ('\u{ac00}'..='\u{d7af}').contains(&c)
}

fn should_merge_ocr_lines(previous: &OcrMessage, current: &OcrMessage) -> bool {
    if previous.speaker != current.speaker {
        return false;
    }

    let prev_bottom = previous.bottom.unwrap_or(previous.top.unwrap_or(0.0));
    let curr_top = current.top.unwrap_or(prev_bottom + 999.0);
    let vertical_gap = curr_top - prev_bottom;
    if !(0.0..=22.0).contains(&vertical_gap) {
        return false;
    }

    let prev_left = previous.left.unwrap_or(0.0);
    let curr_left = current.left.unwrap_or(prev_left);
    (prev_left - curr_left).abs() <= 48.0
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

fn min_opt(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn max_opt(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn resolve_script_path(script_name: &str) -> anyhow::Result<std::path::PathBuf> {
    let cwd = std::env::current_dir().context("failed to resolve current dir")?;
    let candidates = [
        cwd.join("scripts").join(script_name),
        cwd.parent()
            .map(|parent| parent.join("scripts").join(script_name))
            .unwrap_or_else(|| cwd.join("scripts").join(script_name)),
    ];

    candidates
        .into_iter()
        .find(|path| path.exists())
        .ok_or_else(|| anyhow!("script not found: {}", script_name))
}
