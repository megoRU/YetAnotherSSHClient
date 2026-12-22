//! Общие модули клиента. Оба приложения компилируют один и тот же исходный код.
pub(crate) use tokio::task as async_runtime;
#[path = "../../src-tauri/src/config.rs"]
pub mod config;
#[path = "../../src-tauri/src/i18n.rs"]
pub mod i18n;
#[path = "../../src-tauri/src/keychain.rs"]
pub mod keychain;
#[path = "../../src-tauri/src/keys.rs"]
pub mod keys;
#[path = "../../src-tauri/src/logger.rs"]
pub mod logger;
#[path = "../../src-tauri/src/paths.rs"]
pub mod paths;
#[path = "../../src-tauri/src/sanitize.rs"]
pub mod sanitize;
#[path = "../../src-tauri/src/secrets.rs"]
pub mod secrets;
pub mod sftp;
pub mod ssh;
#[path = "../../src-tauri/src/vault.rs"]
pub mod vault;
