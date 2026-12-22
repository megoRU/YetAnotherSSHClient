use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::Serialize;

use crate::{
    config::SshConfig,
    sftp::progress::ProgressBatcher,
    ssh::{
        auth::SessionAuth,
        session::{self, ConnectOutcome, Connection},
    },
};

#[derive(Clone, Default)]
pub struct AppHandle {
    batcher: Arc<ProgressBatcher>,
    connected: Arc<Mutex<HashSet<String>>>,
    log_revision: Arc<AtomicU64>,
}

impl AppHandle {
    pub fn log_revision(&self) -> u64 {
        self.log_revision.load(Ordering::Acquire)
    }

    pub fn connected_servers(&self, ids: HashSet<String>) {
        if let Ok(mut connected) = self.connected.lock() {
            *connected = ids;
        }
    }
}

// GPUI reads MCP status and pending confirmations directly from McpState.
// The existing interactive terminal snapshot protocol belongs to Tauri.
pub(crate) trait Emitter {
    fn emit<T: Serialize + Clone>(&self, event: &str, payload: T) -> Result<(), String>;
}

impl Emitter for AppHandle {
    fn emit<T: Serialize + Clone>(&self, event: &str, _: T) -> Result<(), String> {
        if event == "mcp-terminal-read" {
            return Err(crate::i18n::t("mcp.terminalUnavailable", &[]));
        }
        if event == "mcp-log" {
            self.log_revision.fetch_add(1, Ordering::Release);
        }
        Ok(())
    }
}

pub(crate) async fn connection_status(app: &AppHandle, id: &str) -> (bool, Vec<String>, bool) {
    let connected = app.connected.lock().is_ok_and(|ids| ids.contains(id));
    (connected, Vec::new(), false)
}

pub(crate) async fn terminal_ids(_: &AppHandle, _: &str) -> Vec<String> {
    Vec::new()
}

pub(crate) fn progress_batcher(app: &AppHandle) -> Arc<ProgressBatcher> {
    app.batcher.clone()
}

pub(crate) async fn open_helper_connection(config: &SshConfig) -> Result<Connection, String> {
    crate::secrets::ensure_recovered(&crate::config::load()).await;
    match session::connect(config, &SessionAuth::default()).await {
        Ok(ConnectOutcome::Ready(connection)) => Ok(connection),
        Ok(ConnectOutcome::NeedsSecret { .. }) => Err(crate::i18n::t("terminal.authFailed", &[])),
        Ok(ConnectOutcome::NeedsFingerprint { .. }) => {
            Err(crate::i18n::t("terminal.fingerprintRequired", &[]))
        }
        Err(error) => Err(error.localized()),
    }
}
