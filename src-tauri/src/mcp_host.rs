use std::sync::Arc;

use tauri::Manager;
pub(crate) use tauri::{AppHandle, Emitter};

pub(crate) use crate::ssh::registry::open_helper_connection;

pub(crate) async fn connection_status(app: &AppHandle, id: &str) -> (bool, Vec<String>, bool) {
    let state = app.state::<crate::state::AppState>();
    let (connected, terminals) = state.terminals.server_connection_status(id).await;
    (
        connected,
        terminals,
        state.sftp.is_server_connected(id).await,
    )
}

pub(crate) async fn terminal_ids(app: &AppHandle, id: &str) -> Vec<String> {
    app.state::<crate::state::AppState>()
        .terminals
        .connected_terminal_ids(id)
        .await
}

pub(crate) fn progress_batcher(app: &AppHandle) -> Arc<crate::sftp::progress::ProgressBatcher> {
    app.state::<crate::state::AppState>().sftp.batcher.clone()
}
