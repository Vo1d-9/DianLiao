use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    SelfSide,
    Other,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalCard {
    pub id: String,
    pub goal: String,
    pub user_role: String,
    pub other_role: String,
    pub relationship: String,
    pub tone: String,
    pub constraints: String,
    pub success_strategy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveWindowInfo {
    pub window_id: String,
    pub title: String,
    pub app_name: String,
    pub process_id: u32,
    pub bounds: WindowBounds,
    pub detected_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowBounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedMessage {
    pub id: String,
    pub speaker: String,
    pub text: String,
    pub order: usize,
    pub source_confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedConversation {
    pub session_key: String,
    pub window_id: String,
    pub window_title: String,
    pub app_name: String,
    pub capture_method: String,
    pub confidence: f32,
    pub messages: Vec<CapturedMessage>,
    pub latest_message_from_other: Option<String>,
    pub warnings: Vec<String>,
    pub captured_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplyCandidate {
    pub id: String,
    pub text: String,
    pub style_tags: Vec<String>,
    pub rationale: String,
    pub confidence: f32,
    pub risk_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMemory {
    pub session_key: String,
    pub app_name: String,
    pub recent_messages: Vec<CapturedMessage>,
    pub previous_selected_replies: Vec<ReplyCandidate>,
    pub last_updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_key: String,
    pub app_name: String,
    pub message_count: usize,
    pub last_updated_at: DateTime<Utc>,
}
