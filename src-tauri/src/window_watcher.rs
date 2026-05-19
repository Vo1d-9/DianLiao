use anyhow::{anyhow, Context};
use chrono::Utc;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId,
};

use crate::models::{ActiveWindowInfo, WindowBounds};

pub fn detect_active_window() -> anyhow::Result<ActiveWindowInfo> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err(anyhow!("no active window detected"));
    }

    let title = get_window_title(hwnd)?;
    let bounds = get_window_rect(hwnd)?;
    let process_id = get_process_id(hwnd);

    Ok(ActiveWindowInfo {
        window_id: format!("{:?}", hwnd.0),
        title: title.clone(),
        app_name: infer_app_name(&title),
        process_id,
        bounds,
        detected_at: Utc::now(),
    })
}

fn get_window_title(hwnd: HWND) -> anyhow::Result<String> {
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buffer = vec![0u16; length as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buffer) } as usize;
    String::from_utf16(&buffer[..copied]).context("failed to decode active window title")
}

fn get_window_rect(hwnd: HWND) -> anyhow::Result<WindowBounds> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }
        .ok()
        .context("failed to get window bounds")?;

    Ok(WindowBounds {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    })
}

fn get_process_id(hwnd: HWND) -> u32 {
    let mut process_id = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut process_id));
    }
    process_id
}

fn infer_app_name(title: &str) -> String {
    let lowered = title.to_lowercase();
    if lowered.contains("wechat") {
        "WeChat".into()
    } else if lowered.contains("qq") {
        "QQ".into()
    } else if lowered.contains("wecom") {
        "WeCom".into()
    } else if lowered.contains("dingtalk") {
        "DingTalk".into()
    } else {
        "Unknown Desktop Chat".into()
    }
}
