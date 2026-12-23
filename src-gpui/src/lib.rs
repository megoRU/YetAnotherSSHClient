//! Модули клиента YASSH.
pub(crate) use tokio::task as async_runtime;
pub mod backup_export;
pub mod backup_restore;
pub mod config;
pub mod error;
pub mod i18n;
pub mod keychain;
pub mod keys;
pub mod local_pty;
pub mod logger;
pub mod mcp_danger;
pub mod mcp;
pub mod mcp_host;
pub mod openai_tunnel;
pub mod paths;
pub mod sanitize;
pub mod secrets;
pub mod s3;
pub mod sftp;
pub mod ssh;
pub mod vault;
pub mod telemetry;
#[cfg(test)]
mod tests;
