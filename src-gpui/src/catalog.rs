use super::*;
use yassh_gpui::paths;

pub fn same_server(left: &config::SshConfig, right: &config::SshConfig) -> bool {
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
    pub fn edit_catalog(
        &mut self,
        edit: impl FnOnce(&mut AppConfig),
        cx: &mut Context<Self>,
    ) -> bool {
        let mut next = self.config.clone();
        edit(&mut next);
        let result = if self.config_error {
            Err("gpui.catalogSaveError")
        } else {
            save(&self.config, &mut next)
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
                cx.notify();
                return false;
            }
        }
        self.home_state.notice = None;
        cx.notify();
        true
    }
}

fn save(previous: &AppConfig, next: &mut AppConfig) -> Result<(), &'static str> {
    const ERROR: &str = "gpui.catalogSaveError";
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
    if !removed_ids.is_empty() {
        for (key, store) in [
            ("encryptedPasswords", &mut disk.encrypted_passwords),
            (
                "encryptedKeyPassphrases",
                &mut disk.encrypted_key_passphrases,
            ),
        ] {
            if let Some(store) = store {
                store.retain(|id, _| !removed_ids.contains(id.as_str()));
                object.insert(key.into(), serde_json::to_value(store).map_err(|_| ERROR)?);
            }
        }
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
    match (std::fs::read(&path), original) {
        (Ok(current), Some(original)) if current == original => {}
        (Err(error), None) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(CONFLICT),
    }
    config::write_atomic_sync(&path, &updated).map_err(|_| ERROR)?;
    next.encrypted_passwords = disk.encrypted_passwords;
    next.encrypted_key_passphrases = disk.encrypted_key_passphrases;
    Ok(())
}
