use super::*;
use std::collections::BTreeMap;
use yassh_gpui::config::EncryptedSecret;
use yassh_gpui::keychain::{self, Slot};
use yassh_gpui::paths;
use yassh_gpui::vault;

pub fn same_server(left: &config::SshConfig, right: &config::SshConfig) -> bool {
    if left.s3.is_some() != right.s3.is_some() {
        return false;
    }
    if left.id.is_none() && right.id.is_none() {
        return left.name == right.name
            && left.host == right.host
            && left.effective_port() == right.effective_port()
            && left.user == right.user;
    }
    left.id == right.id
        && left.host == right.host
        && left.effective_port() == right.effective_port()
        && left.user == right.user
}

impl Client {
    pub fn duplicate_favorite(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(source) = self.config.favorites.get(index).cloned() else {
            return;
        };
        let name = if source.name.is_empty() {
            &source.host
        } else {
            &source.name
        };
        let id = paths::new_uuid();
        let mut copy = source.clone();
        copy.id = Some(id.clone());
        copy.name = format!("{name} - {}", self.t("common.copySuffix"));
        copy.fingerprint = None;
        copy.password = None;
        copy.key_passphrase = None;
        if !copy.has_private_key_blob() {
            copy.private_key = None;
        }
        let mut next = self.config.clone();
        next.favorites.push(copy);
        self.commit_catalog(next, Some((&source, &id)), cx);
    }

    pub fn edit_catalog(
        &mut self,
        edit: impl FnOnce(&mut AppConfig),
        cx: &mut Context<Self>,
    ) -> bool {
        let mut next = self.config.clone();
        edit(&mut next);
        self.commit_catalog(next, None, cx)
    }

    fn commit_catalog(
        &mut self,
        mut next: AppConfig,
        duplicate: Option<(&config::SshConfig, &str)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let result = if self.config_error {
            Err(SAVE_ERROR)
        } else {
            save(&self.config, &mut next, duplicate)
        };
        match result {
            Ok(()) => {
                let revoked: Vec<_> = self
                    .config
                    .mcp_allowed_server_ids
                    .iter()
                    .filter(|id| !next.mcp_allowed_server_ids.contains(id))
                    .cloned()
                    .collect();
                if self.config.favorites.iter().any(|favorite| {
                    favorite.id.as_ref().is_some_and(|id| {
                        !next
                            .favorites
                            .iter()
                            .any(|server| server.id.as_ref() == Some(id))
                    })
                }) {
                    yassh_gpui::secrets::stage_removals(&self.config, &next);
                    self.runtime.spawn(yassh_gpui::secrets::flush());
                }
                self.config = next;
                config::update_runtime_config(|current| {
                    current.favorites.clone_from(&self.config.favorites);
                    current
                        .server_categories
                        .clone_from(&self.config.server_categories);
                    current.uncategorized_collapsed = self.config.uncategorized_collapsed;
                    current
                        .encrypted_passwords
                        .clone_from(&self.config.encrypted_passwords);
                    current
                        .encrypted_key_passphrases
                        .clone_from(&self.config.encrypted_key_passphrases);
                });
                for id in revoked {
                    self.change_mcp_access(id, false, cx);
                }
            }
            Err(key) => {
                self.home_state.notice = Some(key);
                self.notify_error("common.error", key, cx);
                return false;
            }
        }
        self.home_state.notice = None;
        cx.notify();
        true
    }
}

const SAVE_ERROR: &str = "gpui.catalogSaveError";

fn save(
    previous: &AppConfig,
    next: &mut AppConfig,
    duplicate: Option<(&config::SshConfig, &str)>,
) -> Result<(), &'static str> {
    const ERROR: &str = SAVE_ERROR;
    const CONFLICT: &str = "gpui.catalogConflict";
    let path = paths::config_path().ok_or(ERROR)?;
    let original = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err(ERROR),
    };
    let (mut value, mut disk) = if let Some(bytes) = &original {
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| ERROR)?;
        let disk: AppConfig = serde_json::from_value(value.clone()).map_err(|_| ERROR)?;
        (value, disk)
    } else {
        let disk = config::default_config();
        let mut fresh = disk.clone();
        fresh.client_id = next.client_id.clone();
        fresh.is_onboarding_completed = next.is_onboarding_completed;
        (serde_json::to_value(fresh).map_err(|_| ERROR)?, disk)
    };
    if disk.favorites != previous.favorites
        || disk.server_categories != previous.server_categories
        || disk.uncategorized_collapsed != previous.uncategorized_collapsed
    {
        return Err(CONFLICT);
    }
    let object = value.as_object_mut().ok_or(ERROR)?;
    let removed_ids: std::collections::BTreeSet<_> = previous
        .favorites
        .iter()
        .filter_map(|server| server.id.as_deref())
        .filter(|id| {
            !next
                .favorites
                .iter()
                .any(|server| server.id.as_deref() == Some(*id))
        })
        .collect();
    let mut system_secrets = Vec::new();
    // Изъять введённые секреты до сериализации избранного. Отсутствие
    // значения при редактировании оставляет сохранённый секрет без изменений.
    for favorite in &mut next.favorites {
        // При замене ключа старый системный слот иначе перекроет новый блоб.
        if let Some(id) = &favorite.id
            && favorite.has_private_key_blob()
            && let Some(old) = previous.favorites.iter().find(|s| s.id.as_ref() == Some(id))
            && old.private_key != favorite.private_key
            && let Some(key) = favorite.private_key_secret()
        {
            let value = vault::decrypt(&key).map_err(|_| ERROR)?;
            system_secrets.push((Slot::PrivateKey(id.clone()), value, true, false));
        }
        for (field, store, slot, secret) in [
            (
                "encryptedPasswords",
                &mut disk.encrypted_passwords,
                Slot::Password as fn(String) -> Slot,
                favorite.password.take(),
            ),
            (
                "encryptedKeyPassphrases",
                &mut disk.encrypted_key_passphrases,
                Slot::KeyPassphrase,
                favorite.key_passphrase.take(),
            ),
        ] {
            let Some(secret) = secret.filter(|s| !s.is_empty()) else { continue };
            let id = favorite.id.as_ref().filter(|id| !id.is_empty()).ok_or(ERROR)?;
            let store = store.get_or_insert_default();
            let sealed = vault::is_unlocked();
            if sealed {
                store.insert(id.clone(), vault::encrypt(&secret).map_err(|_| ERROR)?);
            } else {
                store.remove(id);
            }
            let fresh = !previous.favorites.iter().any(|server| server.id.as_ref() == Some(id));
            system_secrets.push((slot(id.clone()), secret, sealed, fresh));
            object.insert(field.into(), serde_json::to_value(store).map_err(|_| ERROR)?);
        }
    }
    for (key, store, slot, legacy_value) in [
        (
            "encryptedPasswords",
            &mut disk.encrypted_passwords,
            Slot::Password as fn(String) -> Slot,
            duplicate.and_then(|(source, _)| source.password.as_deref()),
        ),
        (
            "encryptedKeyPassphrases",
            &mut disk.encrypted_key_passphrases,
            Slot::KeyPassphrase,
            duplicate.and_then(|(source, _)| source.key_passphrase.as_deref()),
        ),
    ] {
        if removed_ids.is_empty() && duplicate.is_none() {
            continue;
        }
        if let Some(store) = store.as_mut() {
            store.retain(|id, _| !removed_ids.contains(id.as_str()));
        }
        if let Some((source, id)) = duplicate {
            system_secrets.extend(copy_secret(
                store,
                slot,
                source.id.as_deref(),
                id,
                legacy_value,
            )?.map(|(slot, value)| (slot, value, false, true)));
        }
        if let Some(store) = store.as_ref() {
            object.insert(key.into(), serde_json::to_value(store).map_err(|_| ERROR)?);
        }
    }
    if !removed_ids.is_empty() {
        disk.mcp_allowed_server_ids
            .retain(|id| !removed_ids.contains(id.as_str()));
        next.mcp_allowed_server_ids
            .retain(|id| !removed_ids.contains(id.as_str()));
        object.insert(
            "mcpAllowedServerIds".into(),
            serde_json::to_value(&disk.mcp_allowed_server_ids).map_err(|_| ERROR)?,
        );
    }
    object.insert(
        "favorites".into(),
        serde_json::to_value(&next.favorites).map_err(|_| ERROR)?,
    );
    object.insert(
        "serverCategories".into(),
        serde_json::to_value(&next.server_categories).map_err(|_| ERROR)?,
    );
    object.insert(
        "uncategorizedCollapsed".into(),
        next.uncategorized_collapsed.into(),
    );
    let updated = serde_json::to_vec_pretty(&value).map_err(|_| ERROR)?;
    let mut written = Vec::new();
    let result = (|| {
        for (slot, value, sealed, fresh) in &system_secrets {
            let previous = match keychain::read_slot_checked(slot) {
                Ok(previous) => previous,
                Err(_) if *sealed && *fresh => None,
                Err(_) => return Err(ERROR),
            };
            if !keychain::write_slot(slot, value) {
                // An encrypted vault entry is sufficient when there is no
                // previous cache value that could become stale.
                if *sealed && previous.is_none() {
                    continue;
                }
                return Err(ERROR);
            }
            written.push((slot, previous));
        }
        match (std::fs::read(&path), original) {
            (Ok(current), Some(original)) if current == original => {}
            (Err(error), None) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(CONFLICT),
        }
        config::write_atomic_sync(&path, &updated).map_err(|_| ERROR)
    })();
    if let Err(error) = result {
        for (slot, previous) in written {
            if let Some(previous) = previous {
                keychain::write_slot(slot, &previous);
            } else {
                keychain::delete_slot(slot);
            }
        }
        return Err(error);
    }
    next.encrypted_passwords = disk.encrypted_passwords;
    next.encrypted_key_passphrases = disk.encrypted_key_passphrases;
    Ok(())
}

fn copy_secret(
    store: &mut Option<BTreeMap<String, EncryptedSecret>>,
    slot: fn(String) -> Slot,
    source_id: Option<&str>,
    id: &str,
    legacy_value: Option<&str>,
) -> Result<Option<(Slot, String)>, &'static str> {
    // Вольт шифрует секрет без привязки к ID, а системный слот включает ID.
    let encrypted = source_id
        .and_then(|source_id| store.as_ref()?.get(source_id))
        .cloned();
    let cached = match source_id {
        Some(source_id) => match keychain::read_slot_checked(&slot(source_id.to_owned())) {
            Ok(value) => value,
            Err(_) if encrypted.is_some() => None,
            Err(_) => return Err(SAVE_ERROR),
        },
        None => None,
    };
    if let Some(encrypted) = encrypted {
        store
            .get_or_insert_default()
            .insert(id.to_owned(), encrypted);
    } else if cached.is_none()
        && let Some(value) = legacy_value.filter(|value| !value.is_empty())
    {
        if !vault::is_unlocked() {
            return Ok(Some((slot(id.to_owned()), value.to_owned())));
        }
        let encrypted = vault::encrypt(value).map_err(|_| SAVE_ERROR)?;
        store
            .get_or_insert_default()
            .insert(id.to_owned(), encrypted);
    }
    Ok(cached.map(|value| (slot(id.to_owned()), value)))
}
