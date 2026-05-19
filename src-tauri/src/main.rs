mod app_state;
mod capture;
mod commands;
mod conversation;
mod errors;
mod llm;
mod models;
mod session_memory;
mod window_watcher;

use std::sync::Arc;

use app_state::AppState;

fn main() {
    tauri::Builder::default()
        .manage(Arc::new(
            AppState::new().expect("failed to initialize app state"),
        ))
        .invoke_handler(tauri::generate_handler![
            commands::detect_active_window,
            commands::capture_conversation,
            commands::generate_replies,
            commands::store_session_memory,
            commands::load_recent_sessions,
            commands::rewrite_reply
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
