use std::sync::Arc;

use tauri::State;

use crate::app_state::AppState;
use crate::capture;
use crate::conversation;
use crate::errors::AppError;
use crate::models::{
    ActiveWindowInfo, CapturedConversation, GoalCard, ReplyCandidate, SessionSummary,
};
use crate::window_watcher;

#[tauri::command]
pub async fn detect_active_window() -> Result<ActiveWindowInfo, AppError> {
    Ok(window_watcher::detect_active_window()?)
}

#[tauri::command]
pub async fn capture_conversation(
    active_window: ActiveWindowInfo,
) -> Result<CapturedConversation, AppError> {
    Ok(capture::capture_conversation(&active_window).await?)
}

#[tauri::command]
pub async fn generate_replies(
    state: State<'_, Arc<AppState>>,
    goal_card: GoalCard,
    captured_conversation: CapturedConversation,
) -> Result<Vec<ReplyCandidate>, AppError> {
    let session_memory = {
        let store = state
            .session_store
            .lock()
            .map_err(|_| AppError::new("failed to lock session store"))?;
        store.get(&captured_conversation.session_key).cloned()
    };

    let merged_conversation =
        conversation::merge_with_session_memory(&captured_conversation, session_memory.as_ref());
    let prompt = conversation::build_user_prompt(&goal_card, &merged_conversation);
    Ok(state.llm_client.generate_replies(prompt).await?)
}

#[tauri::command]
pub async fn store_session_memory(
    state: State<'_, Arc<AppState>>,
    session_key: String,
    captured_conversation: CapturedConversation,
    selected_reply: ReplyCandidate,
) -> Result<(), AppError> {
    let mut store = state
        .session_store
        .lock()
        .map_err(|_| AppError::new("failed to lock session store"))?;
    store.store_selection(&session_key, captured_conversation, selected_reply)?;
    Ok(())
}

#[tauri::command]
pub async fn load_recent_sessions(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<SessionSummary>, AppError> {
    let store = state
        .session_store
        .lock()
        .map_err(|_| AppError::new("failed to lock session store"))?;
    Ok(store.summaries())
}

#[tauri::command]
pub async fn rewrite_reply(
    state: State<'_, Arc<AppState>>,
    candidate_id: String,
    instruction: String,
    replies: Vec<ReplyCandidate>,
) -> Result<ReplyCandidate, AppError> {
    let selected = replies
        .iter()
        .find(|reply| reply.id == candidate_id)
        .ok_or_else(|| AppError::new("reply candidate not found"))?;

    let mut rewritten = state
        .llm_client
        .rewrite_reply(&selected.text, &instruction)
        .await?;
    rewritten.id = candidate_id;
    Ok(rewritten)
}
