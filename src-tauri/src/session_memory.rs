use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Context;
use chrono::Utc;

use crate::models::{CapturedConversation, ReplyCandidate, SessionMemory, SessionSummary};

pub struct SessionStore {
    path: PathBuf,
    sessions: HashMap<String, SessionMemory>,
}

impl SessionStore {
    pub fn new(data_dir: PathBuf) -> anyhow::Result<Self> {
        let path = data_dir.join("sessions.json");
        let sessions = if path.exists() {
            let content = std::fs::read_to_string(&path).context("failed to read sessions file")?;
            serde_json::from_str(&content).unwrap_or_default()
        } else {
            HashMap::new()
        };

        Ok(Self { path, sessions })
    }

    pub fn get(&self, session_key: &str) -> Option<&SessionMemory> {
        self.sessions.get(session_key)
    }

    pub fn store_selection(
        &mut self,
        session_key: &str,
        captured_conversation: CapturedConversation,
        selected_reply: ReplyCandidate,
    ) -> anyhow::Result<()> {
        let entry = self
            .sessions
            .entry(session_key.to_string())
            .or_insert(SessionMemory {
                session_key: session_key.to_string(),
                app_name: captured_conversation.app_name.clone(),
                recent_messages: Vec::new(),
                previous_selected_replies: Vec::new(),
                last_updated_at: Utc::now(),
            });

        entry.app_name = captured_conversation.app_name;
        entry.recent_messages = captured_conversation
            .messages
            .into_iter()
            .rev()
            .take(24)
            .collect();
        entry.recent_messages.reverse();
        entry.previous_selected_replies.push(selected_reply);
        entry.previous_selected_replies = entry
            .previous_selected_replies
            .iter()
            .rev()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        entry.last_updated_at = Utc::now();

        self.persist()
    }

    pub fn summaries(&self) -> Vec<SessionSummary> {
        let mut summaries = self
            .sessions
            .values()
            .map(|session| SessionSummary {
                session_key: session.session_key.clone(),
                app_name: session.app_name.clone(),
                message_count: session.recent_messages.len(),
                last_updated_at: session.last_updated_at,
            })
            .collect::<Vec<_>>();
        summaries.sort_by(|a, b| b.last_updated_at.cmp(&a.last_updated_at));
        summaries
    }

    fn persist(&self) -> anyhow::Result<()> {
        let content =
            serde_json::to_string_pretty(&self.sessions).context("failed to serialize sessions")?;
        std::fs::write(&self.path, content).context("failed to write sessions file")?;
        Ok(())
    }
}
