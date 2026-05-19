use anyhow::{anyhow, Context};
use chrono::Utc;
use serde::Deserialize;
use tokio::process::Command;
use tokio::time::{timeout, Duration};
use uuid::Uuid;

use crate::capture::native_accessibility;
use crate::models::{ActiveWindowInfo, CapturedConversation, CapturedMessage};

#[derive(Debug, Deserialize)]
struct ScriptPayload {
    window_title: String,
    messages: Vec<ScriptMessage>,
    warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ScriptMessage {
    speaker: String,
    text: String,
    confidence: f32,
}

pub async fn capture(active_window: &ActiveWindowInfo) -> anyhow::Result<CapturedConversation> {
    match native_accessibility::capture(active_window).await {
        Ok(conversation) => return Ok(conversation),
        Err(native_error) => match capture_with_script(active_window).await {
            Ok(mut conversation) => {
                conversation.warnings.push(format!(
                    "Native accessibility capture failed: {}",
                    native_error
                ));
                return Ok(conversation);
            }
            Err(script_error) => {
                return Err(native_error).context(format!(
                    "PowerShell UIAutomation fallback also failed: {}",
                    script_error
                ));
            }
        },
    }
}

async fn capture_with_script(
    active_window: &ActiveWindowInfo,
) -> anyhow::Result<CapturedConversation> {
    if active_window.title.trim().is_empty() {
        return Err(anyhow!(
            "active window title is empty; accessibility capture requires a window title"
        ));
    }

    let script_path = resolve_script_path("capture_accessibility.ps1")?;

    let output_future = Command::new("powershell")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(script_path)
        .arg("-WindowTitle")
        .arg(&active_window.title)
        .output();

    let output = match timeout(Duration::from_secs(6), output_future).await {
        Ok(result) => result.context("failed to execute accessibility capture script")?,
        Err(_) => return Err(anyhow!("accessibility capture timed out after 6 seconds")),
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(anyhow!(
            "accessibility capture failed: {}{}{}",
            stderr.trim(),
            if stdout.trim().is_empty() {
                ""
            } else {
                " | stdout: "
            },
            stdout.trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let payload: ScriptPayload =
        serde_json::from_str(&stdout).context("failed to parse accessibility capture payload")?;

    if payload.messages.is_empty() {
        return Err(anyhow!("no messages extracted from accessibility provider"));
    }

    let messages = payload
        .messages
        .into_iter()
        .enumerate()
        .map(|(index, message)| CapturedMessage {
            id: Uuid::new_v4().to_string(),
            speaker: normalize_speaker(&message.speaker).to_string(),
            text: message.text,
            order: index + 1,
            source_confidence: message.confidence.clamp(0.0, 1.0),
        })
        .collect::<Vec<_>>();

    let latest_message_from_other = messages
        .iter()
        .rev()
        .find(|message| message.speaker == "other")
        .map(|message| message.text.clone());

    let confidence = if messages.is_empty() {
        0.0
    } else {
        messages.iter().map(|m| m.source_confidence).sum::<f32>() / messages.len() as f32
    };

    Ok(CapturedConversation {
        session_key: format!("{}::{}", active_window.app_name, payload.window_title),
        window_id: active_window.window_id.clone(),
        window_title: payload.window_title,
        app_name: active_window.app_name.clone(),
        capture_method: "accessibility".into(),
        confidence,
        messages,
        latest_message_from_other,
        warnings: payload.warnings,
        captured_at: Utc::now(),
    })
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

fn normalize_speaker(raw: &str) -> &'static str {
    match raw.to_lowercase().as_str() {
        "self" | "me" => "self",
        "other" => "other",
        _ => "unknown",
    }
}
