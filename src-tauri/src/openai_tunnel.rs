//! Tauri-команды клиента Secure MCP Tunnel. Транспорт общий с GPUI.
use crate::{error::AppResult, state::AppState};
use tauri::{AppHandle, Manager, State};

#[path = "openai_tunnel_core.rs"]
mod core;
pub(crate) use core::{shutdown, TunnelState, TunnelStatus};

pub(crate) async fn initialize(app: &AppHandle) {
    let state = app.state::<AppState>();
    core::initialize(app, &state.openai_tunnel, &state.mcp).await;
}

#[tauri::command]
pub(crate) async fn get_openai_tunnel(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<TunnelStatus> {
    core::get_status(&app, &state.openai_tunnel, &state.mcp).await
}

#[tauri::command]
pub(crate) async fn save_openai_tunnel(
    app: AppHandle,
    state: State<'_, AppState>,
    tunnel_id: String,
    api_key: String,
    enabled: bool,
    auto_start: bool,
    forget_key: bool,
) -> AppResult<TunnelStatus> {
    core::save_profile(
        &app,
        &state.openai_tunnel,
        &state.mcp,
        tunnel_id,
        api_key,
        enabled,
        auto_start,
        forget_key,
    )
    .await
}
