use crate::{
    config::AppConfig,
    error::{AppError, AppResult},
    vault,
};
use std::collections::BTreeMap;

pub async fn prepare_config_export(snapshot: AppConfig) -> AppResult<AppConfig> {
    let (mut snapshot, passwords) = crate::async_runtime::spawn_blocking(move || {
        let passwords = crate::secrets::passwords_missing_from_backup(&snapshot)?;
        Ok::<_, String>((snapshot, passwords))
    })
    .await
    .map_err(|err| AppError::with_source("errors.backupPasswordReadFailed", err.to_string()))?
    .map_err(|err| AppError::with_source("errors.backupPasswordReadFailed", err))?;

    if !passwords.is_empty() {
        let has_salt = snapshot
            .encryption
            .as_ref()
            .is_some_and(|info| !info.salt.is_empty());
        if !has_salt || !crate::secrets::ensure_recovered(&snapshot).await {
            return Err(AppError::Key("errors.backupVaultLocked"));
        }
        if !crate::secrets::verify_vault(&snapshot) {
            return Err(AppError::Key("errors.vaultDecryptFailed"));
        }

        let encrypted = snapshot
            .encrypted_passwords
            .get_or_insert_with(BTreeMap::new);
        for (id, password) in passwords {
            let secret = vault::encrypt(&password)
                .map_err(|err| AppError::with_source("errors.backupPasswordEncryptFailed", err))?;
            encrypted.insert(id, secret);
        }
    }

    for favorite in &mut snapshot.favorites {
        favorite.strip_secrets();
    }
    snapshot.cached_recovery_key = None;
    snapshot.secrets_in_system_store = None;
    // Токен MCP — ключ к выполнению команд на серверах, а бэкап хранят и
    // передают как обычный файл. При импорте токен всё равно выпускается
    // заново.
    snapshot.mcp_token = String::new();

    Ok(snapshot)
}
