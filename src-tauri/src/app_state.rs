use std::sync::Mutex;

use anyhow::Context;
use directories::ProjectDirs;

use crate::llm::LlmClient;
use crate::session_memory::SessionStore;

pub struct AppState {
    pub session_store: Mutex<SessionStore>,
    pub llm_client: LlmClient,
}

impl AppState {
    pub fn new() -> anyhow::Result<Self> {
        let project_dirs = ProjectDirs::from("com", "codex", "goal-chat-agent")
            .context("failed to resolve app data directory")?;
        let data_dir = project_dirs.data_dir();
        std::fs::create_dir_all(data_dir)?;

        Ok(Self {
            session_store: Mutex::new(SessionStore::new(data_dir.to_path_buf())?),
            llm_client: LlmClient::from_env(),
        })
    }
}
