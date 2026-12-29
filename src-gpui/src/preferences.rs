//! Настройки GPUI обновляют только свои поля в общем профиле.
use super::*;
use config::WindowGeometry as Geometry;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use yassh_gpui::paths;

mod geometry;
pub(crate) use geometry::MIN_SIZE;

// Белый список для переноса старых настроек и частичной записи профиля.
macro_rules! preferences {
    ($($name:ident: $ty:ty),* $(,)?) => {
        #[derive(Default, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase", deny_unknown_fields)]
        pub(super) struct State {
            #[serde(skip)]
            save_failed: bool,
            #[serde(rename = "gpuiGeometry", alias = "geometry", skip_serializing_if = "Option::is_none")]
            geometry: Option<Geometry>,
            #[serde(rename = "gpuiSection", alias = "section")]
            pub section: String,
            $(#[serde(skip_serializing_if = "Option::is_none")]
            $name: Option<$ty>,)*
        }
        impl State {
            pub fn apply(&self, c: &mut AppConfig) {
                c.gpui_geometry = self.geometry.or(c.gpui_geometry);
                c.gpui_section = Some(self.section.clone());
                $(if let Some(value) = &self.$name {
                    c.$name = value.clone();
                })*
            }
            fn capture(&mut self, c: &AppConfig) {
                $(self.$name = Some(c.$name.clone());)*
            }
        }
    };
}

preferences! {
    theme: String, language: String, ui_font_name: String, ui_font_size: u16,
    server_card_size: String, sidebar_enabled: bool, sidebar_position: String,
    terminal_theme: String, terminal_font_name: String, terminal_font_size: u16,
    terminal_scroll_sensitivity: u16, terminal_scrollback: u32,
    enable_terminal_context_menu: bool, keyword_highlighting: bool,
    active_tab_color_enabled: bool, always_show_hover_on_inactive_tabs: bool,
    sftp_sound_enabled: bool, sftp_sound_volume: f32, sftp_flash_icon: bool,
    sftp_delete_partial_on_cancel: bool, file_associations: BTreeMap<String, String>,
    is_onboarding_completed: bool, telemetry_enabled: bool, client_id: String,
    mcp_enabled: bool, mcp_port: u16, mcp_listen_address: String,
    mcp_dangerous_command_mode: String, mcp_disabled_danger_commands: Vec<String>,
    mcp_allowed_server_ids: Vec<String>,
}

impl State {
    // У окна GPUI и его stdio-моста общий токен.
    fn mcp_token_path() -> Option<PathBuf> {
        Some(paths::config_dir()?.join(".minissh_gpui_mcp_token"))
    }

    pub fn apply_mcp_token(config: &mut AppConfig) {
        if let Some(token) = Self::mcp_token_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .filter(|token| !token.is_empty())
        {
            config.mcp_token = token;
        }
    }

    pub fn store_mcp_token(token: &str) -> Result<(), String> {
        let path = Self::mcp_token_path().ok_or_else(|| "mcp.clientConfigCopyError".to_owned())?;
        config::write_atomic_sync(&path, token.as_bytes()).map_err(|error| error.to_string())
    }

    pub fn load(config: &mut AppConfig, migrate: bool) -> Result<Self, String> {
        let profile = paths::config_path().ok_or("Missing profile path")?;
        Self::load_from(config, migrate, &profile)
    }

    fn load_from(
        config: &mut AppConfig,
        migrate: bool,
        profile: &std::path::Path,
    ) -> Result<Self, String> {
        // Уже перенесённый профиль приоритетнее старого файла, даже если
        // прошлый запуск прервался между записью и удалением.
        if config.gpui_section.is_none() {
            let path = profile.with_file_name(".minissh_gpui.json");
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let state: Self =
                        serde_json::from_slice(&bytes).map_err(|_| "Invalid legacy preferences")?;
                    state.apply(config);
                    if migrate {
                        state.persist(profile, Some(config))?;
                        if std::fs::read(&path).ok().as_ref() == Some(&bytes)
                            && let Err(error) = std::fs::remove_file(path)
                        {
                            eprintln!("GPUI: {error}");
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(Self {
            geometry: config.gpui_geometry,
            section: config.gpui_section.clone().unwrap_or_default(),
            ..Self::default()
        })
    }

    pub fn bounds(
        &self,
        config: Option<&AppConfig>,
        cx: &App,
    ) -> (WindowBounds, Option<DisplayId>) {
        geometry::bounds(self.geometry, config, cx)
    }

    fn merge(
        &self,
        original: Option<&[u8]>,
        initial: Option<&AppConfig>,
    ) -> Result<Vec<u8>, String> {
        let mut profile: serde_json::Value = match original {
            Some(bytes) => {
                serde_json::from_slice::<AppConfig>(bytes).map_err(|_| "Invalid profile")?;
                serde_json::from_slice(bytes).map_err(|e| e.to_string())?
            }
            None => {
                let mut fresh = config::default_config();
                if let Some(initial) = initial {
                    fresh.language.clone_from(&initial.language);
                    fresh.mcp_token.clone_from(&initial.mcp_token);
                }
                serde_json::to_value(fresh).map_err(|e| e.to_string())?
            }
        };
        let fields = profile.as_object_mut().ok_or("Invalid profile")?;
        let serde_json::Value::Object(patch) =
            serde_json::to_value(self).map_err(|e| e.to_string())?
        else {
            return Err("Invalid preferences".into());
        };
        fields.extend(patch);
        if let Some(favorites) = fields.shift_remove("favorites") {
            fields.insert("favorites".into(), favorites);
        }
        serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())
    }

    fn persist(&self, path: &std::path::Path, migration: Option<&AppConfig>) -> Result<(), String> {
        // После конфликта заново читаем профиль и накладываем изменения на свежую версию.
        let mut retries = if migration.is_some() { 0 } else { 2 };
        loop {
            let original = match std::fs::read(path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.to_string()),
            };
            let updated = self.merge(original.as_deref(), migration)?;
            match config::commit_profile(path, original.as_deref(), &updated) {
                Err(e) if e == "gpui.catalogConflict" && retries > 0 => {
                    retries -= 1;
                    continue;
                }
                result => result?,
            }
            if migration.is_some() && std::fs::read(path).map_err(|e| e.to_string())? != updated {
                return Err("Could not verify migrated preferences".into());
            }
            return Ok(());
        }
    }

    pub(super) fn flush(&mut self) {
        self.save_failed = true;
        let Some(path) = paths::config_path() else {
            return;
        };
        if let Err(error) = self.persist(&path, None) {
            eprintln!("GPUI: {error}");
        } else {
            // Перемещение окна не должно перезаписывать настройки из фоновых задач.
            *self = Self {
                geometry: self.geometry,
                section: std::mem::take(&mut self.section),
                ..Self::default()
            };
        }
    }
}

impl Client {
    pub fn observe_preferences(window: &mut Window, cx: &mut Context<Self>) {
        let mut screen = None;
        cx.observe_window_bounds(window, move |this, window, cx| {
            if this.config_error {
                return;
            }
            // Сохраняем последний допустимый размер и при немедленном сворачивании.
            if let Some(g) = geometry::capture(window, cx, &mut screen) {
                this.preferences.geometry = Some(g);
            } else {
                return;
            }
            // После серии WM_MOVE/WM_SIZE уточняем границы и DPI перед записью.
            this.save_task = Some(cx.spawn_in(window, async move |view, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let _ = view.update_in(cx, |this, w, cx| this.flush_window(w, cx));
            }));
        })
        .detach();
        cx.observe_window_activation(window, |this, w, cx| {
            if !w.is_window_active() {
                this.flush_window(w, cx);
            }
        })
        .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            view.update(cx, |this, cx| {
                if !this.settings_state.can_close() {
                    return false;
                }
                this.flush_window(w, cx);
                true
            })
            .unwrap_or(true)
        });
        cx.on_release(|this, _| {
            if this.save_task.is_some() || this.preferences.save_failed {
                this.preferences.flush();
            }
        })
        .detach();
    }

    pub(super) fn flush_window(&mut self, w: &Window, cx: &App) {
        if self.config_error {
            return;
        }
        if let Some(g) = geometry::capture(w, cx, &mut None) {
            self.preferences.geometry = Some(g);
        }
        let changed = self.config.gpui_geometry != self.preferences.geometry;
        if changed {
            self.config.gpui_geometry = self.preferences.geometry;
            config::update_runtime_config(|current| {
                current.gpui_geometry = self.config.gpui_geometry
            });
        }
        let pending = self.save_task.take().is_some();
        if changed || pending || self.preferences.save_failed {
            self.preferences.flush();
        }
    }

    pub fn save_preferences(&mut self, cx: &mut Context<Self>) {
        if !self.config_error {
            self.preferences.capture(&self.config);
            config::update_runtime_config(|config| self.preferences.apply(config));
            self.schedule_save(cx);
        }
    }

    pub fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.config_error {
            return;
        }
        self.config.gpui_geometry = self.preferences.geometry;
        self.config.gpui_section = Some(self.preferences.section.clone());
        config::update_runtime_config(|current| {
            current.gpui_geometry = self.config.gpui_geometry;
            current.gpui_section.clone_from(&self.config.gpui_section);
        });
        self.save_task = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = view.update(cx, |this, _| {
                this.preferences.flush();
                this.save_task = None;
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, State, paths};
    use std::fs;

    #[test]
    fn migration_preserves_catalog_and_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join(paths::CONFIG_FILE_NAME);
        let legacy = dir.path().join(".minissh_gpui.json");
        let original = serde_json::json!({
            "language":"en", "theme":"Light", "custom":{"a":1},
            "favorites":[{"name":"server","user":"user","host":"localhost","port":22}],
            "serverCategories":[{"id":"local","name":"Local"}],
            "mcpToken": paths::secure_random_base64(24).unwrap()
        });
        fs::write(&profile, serde_json::to_vec(&original).unwrap()).unwrap();
        let old = br#"{"theme":"Dark","section":"terminal","geometry":{"x":1,"y":2,"width":900,"height":700,"maximized":true}}"#;
        fs::write(&legacy, old).unwrap();
        let mut config: AppConfig = serde_json::from_value(original.clone()).unwrap();
        let mut bridge = config.clone();
        State::load_from(&mut bridge, false, &profile).unwrap();
        assert_eq!(bridge.theme, "Dark");
        assert!(legacy.exists());
        State::load_from(&mut config, true, &profile).unwrap();
        assert!(!legacy.exists());
        let bytes = fs::read(&profile).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for field in [
            "favorites",
            "serverCategories",
            "custom",
            "mcpToken",
            "language",
        ] {
            assert!(saved[field] == original[field]);
        }
        let mut loaded: AppConfig = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded.theme, "Dark");
        assert_eq!(loaded.gpui_section.as_deref(), Some("terminal"));
        assert!(loaded.gpui_geometry.unwrap().maximized);
        fs::write(&legacy, br#"{"theme":"Light"}"#).unwrap();
        State::load_from(&mut loaded, true, &profile).unwrap();
        assert_eq!(loaded.theme, "Dark");
        assert!(fs::read(&profile).unwrap() == bytes);
    }

    #[test]
    fn preferences_only_profile_keeps_onboarding_and_language() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join(paths::CONFIG_FILE_NAME);
        let legacy = dir.path().join(".minissh_gpui.json");
        fs::write(
            &legacy,
            br#"{"isOnboardingCompleted":false,"language":"en","sftpSoundVolume":0}"#,
        )
        .unwrap();
        State::load_from(&mut AppConfig::default(), true, &profile).unwrap();
        let saved: AppConfig = serde_json::from_slice(&fs::read(profile).unwrap()).unwrap();
        assert!(!saved.is_onboarding_completed);
        assert_eq!(saved.language, "en");
        assert_eq!(saved.sftp_sound_volume, 0.);
        assert!(!legacy.exists());
    }

    #[test]
    fn invalid_files_are_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join(paths::CONFIG_FILE_NAME);
        let legacy = dir.path().join(".minissh_gpui.json");
        for (main, old) in [("{", "{}"), ("{}", "{"), ("{}", r#"{"favorites":[]}"#)] {
            fs::write(&profile, main).unwrap();
            fs::write(&legacy, old).unwrap();
            assert!(State::load_from(&mut AppConfig::default(), true, &profile).is_err());
            assert_eq!(fs::read_to_string(&profile).unwrap(), main);
            assert_eq!(fs::read_to_string(&legacy).unwrap(), old);
        }
    }
}
