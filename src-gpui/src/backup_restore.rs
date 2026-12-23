//! Восстановление конфигурации и ротация ключа вольта, общие для Tauri и GPUI.
use crate::{
    config::{self, AppConfig},
    error::{AppError, AppResult},
    mcp, paths, vault,
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultKeyMaterial {
    pub recovery_key: String,
    pub config: AppConfig,
}

pub(crate) async fn cache_recovery_key(recovery_key: &str, config: &mut AppConfig) {
    let cached = crate::keychain::write_slot_async(
        crate::keychain::Slot::RecoveryKey,
        recovery_key.to_owned(),
    )
    .await;
    if cached {
        crate::logger::info("Vault", "Recovery key cached in system credential store");
        config.cached_recovery_key = Some(crate::keychain::cache_marker().to_owned());
    } else {
        config.cached_recovery_key = None;
    }
}

pub async fn regenerate_key() -> AppResult<Option<VaultKeyMaterial>> {
    let result = regenerate_key_inner().await;
    if result.is_err() {
        vault::lock();
    }
    result
}

async fn regenerate_key_inner() -> AppResult<Option<VaultKeyMaterial>> {
    let mut config = config::ensure_vault_initialized().await;
    if !vault::is_unlocked()
        && (config::has_sealed_secrets(&config)
            || config
                .encryption
                .as_ref()
                .is_some_and(|info| info.check.is_some()))
    {
        // Ключ восстановления может уже находиться в системном хранилище.
        // Откроем вольт перед ротацией, иначе пользователь с сохранённым
        // ключом получит отказ только потому, что приложение перезапустили.
        let Some(recovery_key) = crate::keychain::load_recovery_key_async().await else {
            return Ok(None);
        };
        let Some(encryption) = config.encryption.as_ref() else {
            return Ok(None);
        };
        if vault::unlock_async(&recovery_key, &encryption.salt)
            .await
            .is_err()
            || !crate::secrets::verify_vault(&config)
        {
            vault::lock();
            return Ok(None);
        }
    }

    // Сначала расшифровываем все секреты старым ключом. Если хотя бы один
    // блоб повреждён, ротацию нельзя продолжать: иначе он будет потерян при
    // записи нового конфига.
    let mut passwords: Vec<(String, String)> = Vec::new();
    if let Some(map) = config.encrypted_passwords.as_ref() {
        for (id, secret) in map {
            let value = vault::decrypt(secret).map_err(|err| {
                crate::error::AppError::with_source("errors.vaultDecryptFailed", err)
            })?;
            passwords.push((id.clone(), value));
        }
    }
    let mut key_passphrases: Vec<(String, String)> = Vec::new();
    if let Some(map) = config.encrypted_key_passphrases.as_ref() {
        for (id, secret) in map {
            let value = vault::decrypt(secret).map_err(|err| {
                crate::error::AppError::with_source("errors.vaultDecryptFailed", err)
            })?;
            key_passphrases.push((id.clone(), value));
        }
    }
    let mut keys: Vec<(String, String)> = Vec::new();
    for favorite in &config.favorites {
        if favorite.private_key.is_some() {
            let id = favorite.id.clone().ok_or_else(|| {
                crate::error::AppError::with_source(
                    "errors.vaultDecryptFailed",
                    "Private key has no server ID",
                )
            })?;
            let secret = favorite.private_key_secret().ok_or_else(|| {
                crate::error::AppError::with_source(
                    "errors.vaultDecryptFailed",
                    "Invalid encrypted private key",
                )
            })?;
            let value = vault::decrypt(&secret).map_err(|err| {
                crate::error::AppError::with_source("errors.vaultDecryptFailed", err)
            })?;
            keys.push((id, value));
        }
    }

    let new_recovery_key = paths::secure_random_base64(32)
        .map_err(|err| crate::error::AppError::with_source("errors.vaultDecryptFailed", err))?;
    let new_salt = paths::secure_random_base64(16)
        .map_err(|err| crate::error::AppError::with_source("errors.vaultDecryptFailed", err))?;
    vault::unlock_async(&new_recovery_key, &new_salt)
        .await
        .map_err(|err| crate::error::AppError::with_source("errors.vaultDecryptFailed", err))?;

    let mut new_passwords = BTreeMap::new();
    for (id, value) in passwords {
        let secret = vault::encrypt(&value)
            .map_err(|err| crate::error::AppError::with_source("errors.vaultDecryptFailed", err))?;
        new_passwords.insert(id, secret);
    }
    let mut new_key_passphrases = BTreeMap::new();
    for (id, value) in key_passphrases {
        let secret = vault::encrypt(&value)
            .map_err(|err| crate::error::AppError::with_source("errors.vaultDecryptFailed", err))?;
        new_key_passphrases.insert(id, secret);
    }
    config.encrypted_passwords = Some(new_passwords);
    config.encrypted_key_passphrases = Some(new_key_passphrases);

    // Перешифровка привязана к стабильному `favorite.id`, а не к индексу.
    for favorite in &mut config.favorites {
        let (Some(id), Some(_)) = (favorite.id.clone(), favorite.private_key.clone()) else {
            continue;
        };
        match keys.iter().find(|(key_id, _)| *key_id == id) {
            Some((_, content)) => {
                let secret = vault::encrypt(content).map_err(|err| {
                    crate::error::AppError::with_source("errors.vaultDecryptFailed", err)
                })?;
                favorite.private_key = Some(serde_json::to_value(secret).map_err(|err| {
                    crate::error::AppError::with_source(
                        "errors.vaultDecryptFailed",
                        err.to_string(),
                    )
                })?);
            }
            None => {
                return Err(crate::error::AppError::with_source(
                    "errors.vaultDecryptFailed",
                    "Private key disappeared during vault rotation",
                ));
            }
        }
    }

    let check = vault::encrypt("YASSH_VAULT_VERIFY")
        .map_err(|err| crate::error::AppError::with_source("errors.vaultDecryptFailed", err))?;
    config.encryption = Some(config::EncryptionInfo {
        version: 1,
        salt: new_salt,
        check: Some(check),
    });
    // Сами секреты не менялись — менялась только обёртка, — поэтому записи в
    // системном хранилище остаются годными. Перенос выполняется на случай, если
    // до смены ключа он не прошёл: вольт сейчас открыт, миграция повторится.
    let report = crate::secrets::migrate_async(config.clone()).await;
    config.secrets_in_system_store = Some(report.is_complete());

    config::save_async(config.clone())
        .await
        .map_err(|err| crate::error::AppError::with_source("errors.vaultDecryptFailed", err))?;

    // Сохраняем ключ восстановления только после успешной записи нового
    // конфига. Если системное хранилище обновится раньше и запись конфига
    // завершится ошибкой, старый конфиг больше нельзя будет открыть.
    cache_recovery_key(&new_recovery_key, &mut config).await;
    // Конфиг с новой солью уже записан. Даже если не удалось обновить маркер
    // системного хранилища, пользователь должен получить действующий ключ.
    if let Err(err) = config::save_async(config.clone()).await {
        crate::logger::warn(
            "Vault",
            &format!("Could not update recovery key cache marker: {err}"),
        );
    }

    Ok(Some(VaultKeyMaterial {
        recovery_key: new_recovery_key,
        config,
    }))
}

pub async fn unlock_key(recovery_key: &str) -> AppResult<Option<AppConfig>> {
    let recovery_key = recovery_key.trim();
    if recovery_key.is_empty() {
        return Ok(None);
    }
    let mut config = config::load();
    config::initialize_vault(&mut config);

    let Some(encryption) = config.encryption.clone() else {
        return Ok(None);
    };
    if encryption.salt.is_empty() {
        return Ok(None);
    }
    if vault::unlock_async(recovery_key, &encryption.salt)
        .await
        .is_err()
    {
        vault::lock();
        return Ok(None);
    }

    // Проверяем, что ключ действительно открывает хранилище: иначе пользователь
    // получил бы «успех» и пустые пароли вместо запроса ключа заново.
    let valid = crate::secrets::verify_vault(&config);
    if !valid {
        vault::lock();
        return Ok(None);
    }

    config::migrate_private_key_paths(&mut config);
    cache_recovery_key(recovery_key, &mut config).await;

    // Пользователь только что ввёл ключ руками: вольт открыт, секреты можно
    // перенести в системное хранилище, чтобы в следующий раз их не требовали.
    let report = crate::secrets::migrate_async(config.clone()).await;
    config.secrets_in_system_store = Some(report.is_complete());

    config::save_async(config.clone())
        .await
        .map_err(|err| crate::error::AppError::with_source("errors.vaultDecryptFailed", err))?;
    crate::secrets::flush().await;

    Ok(Some(config))
}

pub async fn restore_config(path: std::path::PathBuf) -> AppResult<AppConfig> {
    apply_config_restore(prepare_config_restore(path).await?).await
}

pub async fn prepare_config_restore(path: std::path::PathBuf) -> AppResult<AppConfig> {
    let raw = tokio::fs::read_to_string(path).await.map_err(|err| {
        crate::error::AppError::with_source("errors.invalidConfigFormat", err.to_string())
    })?;
    let mut value: serde_json::Value = serde_json::from_str(&raw).map_err(|err| {
        crate::error::AppError::with_source("errors.invalidConfigFormat", err.to_string())
    })?;
    if !value.as_object().is_some_and(|object| {
        [
            "favorites",
            "theme",
            "language",
            "encryption",
            "terminalFontName",
        ]
        .iter()
        .any(|key| object.contains_key(*key))
    }) {
        return Err(AppError::Key("errors.invalidConfigFormat"));
    }
    // Экспорт мог быть сделан до перехода на режимы `ask` / `allow`.
    crate::config::migrate_danger_mode(&mut value);
    let mut incoming: AppConfig = serde_json::from_value(value).map_err(|err| {
        crate::error::AppError::with_source("errors.invalidConfigFormat", err.to_string())
    })?;

    // Legacy-конфиги с серверами без зашифрованных паролей допустимы. Если
    // зашифрованные пароли есть, для их расшифровки обязательна соль.
    let has_passwords = incoming
        .encrypted_passwords
        .as_ref()
        .is_some_and(|values| !values.is_empty())
        || incoming
            .encrypted_key_passphrases
            .as_ref()
            .is_some_and(|values| !values.is_empty())
        || incoming
            .favorites
            .iter()
            .any(|favorite| favorite.private_key_secret().is_some());
    let has_encryption = incoming
        .encryption
        .as_ref()
        .is_some_and(|value| !value.salt.is_empty());
    if has_passwords && !has_encryption {
        return Err(crate::error::AppError::Key("errors.invalidConfigFormat"));
    }

    // Токен из файла не принимается: чужой конфиг с известным автору токеном,
    // включённым MCP на `0.0.0.0` и режимом `allow` открыл бы выполнение команд
    // на серверах любому в сети. Выпускается до очистки секретов, чтобы ошибка
    // генератора не оставила импорт наполовину выполненным.
    incoming.mcp_token = mcp::new_token()
        .map_err(|err| crate::error::AppError::with_source("errors.invalidConfigFormat", err))?;

    // Текущее хранилище закрывается до переключения конфига: ключ нового
    // конфига другой, иначе расшифровка чужих блобов падала бы в UI.
    //
    // Заодно вычищаются слоты прежних серверов: импортированный конфиг может
    // содержать те же `id`, и без очистки он подхватил бы чужие пароли из
    // системного хранилища.
    incoming.cached_recovery_key = None;
    // Слоты прежних серверов удалены, а записи импортированного конфига в
    // системном хранилище ещё нет: перенос выполнит фоновая миграция.
    incoming.secrets_in_system_store = None;

    for favorite in &mut incoming.favorites {
        favorite.password = None;
        favorite.key_passphrase = None;
        // `privateKey` сохраняем: blob зашифрован тем же ключом вольта
        // (salt/recovery key), что и `encryptedPasswords` импортированного конфига.
    }

    Ok(incoming)
}

pub async fn apply_config_restore(incoming: AppConfig) -> AppResult<AppConfig> {
    use crate::keychain::{self, Slot};
    let previous = config::load();
    let mut ids: std::collections::BTreeSet<_> = previous
        .favorites
        .iter()
        .chain(&incoming.favorites)
        .filter_map(|favorite| favorite.id.clone())
        .collect();
    for profile in [&previous, &incoming] {
        for (_, server_ids) in crate::secrets::vault_secret_ids(profile) {
            ids.extend(server_ids.into_iter().map(str::to_owned));
        }
    }
    let slots = std::iter::once(Slot::RecoveryKey)
        .chain(ids.into_iter().flat_map(|id| {
            [
                Slot::Password(id.clone()),
                Slot::KeyPassphrase(id.clone()),
                Slot::PrivateKey(id),
            ]
        }))
        .collect::<Vec<_>>();
    // Удаляем прежние слоты до переключения профиля, но сохраняем их в памяти
    // до успешной записи. При ошибке ввода-вывода восстанавливаем кэш секретов.
    let saved_slots =
        crate::async_runtime::spawn_blocking(move || -> AppResult<Vec<(Slot, String)>> {
            let mut saved = Vec::new();
            for slot in slots {
                if let Some(value) = keychain::read_slot_checked(&slot)
                    .map_err(|_| AppError::Key("errors.invalidConfigFormat"))?
                {
                    saved.push((slot, value));
                }
            }
            for (slot, _) in &saved {
                if !keychain::delete_slot(slot) {
                    for (slot, value) in &saved {
                        keychain::write_slot(slot, value);
                    }
                    return Err(AppError::Key("errors.invalidConfigFormat"));
                }
            }
            Ok(saved)
        })
        .await
        .map_err(|_| AppError::Key("errors.invalidConfigFormat"))??;
    vault::lock();
    if let Err(err) = config::save_async(incoming).await {
        let _ = crate::async_runtime::spawn_blocking(move || {
            for (slot, value) in saved_slots {
                keychain::write_slot(&slot, &value);
            }
        })
        .await;
        return Err(AppError::with_source("errors.invalidConfigFormat", err));
    }
    config::clear_cache();
    Ok(config::load())
}
