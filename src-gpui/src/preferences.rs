//! Локальные настройки GPUI. Не перезаписываем профиль Tauri, в котором
//! могут оставаться открытые в другом процессе подключения и данные вольта.
use super::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use yassh_gpui::paths;

#[cfg(all(debug_assertions, feature = "hot-reload"))]
const HMR_WINDOW: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/target/hmr-window.json");

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Geometry {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

impl Geometry {
    fn capture(w: &Window) -> Option<Self> {
        if w.is_fullscreen() {
            return None;
        }
        // При сворачивании Windows перемещает окно в (-32000, -32000)
        // в физических пикселях ещё до уведомления о смене видимости.
        #[cfg(windows)]
        if w.bounds().origin.y * w.scale_factor() < px(-30000.) {
            return None;
        }
        let state = w.window_bounds();
        let b = state.get_bounds();
        if b.size.width < px(780.) || b.size.height < px(520.) {
            return None;
        }
        Some(Self {
            x: b.origin.x.into(),
            y: b.origin.y.into(),
            width: b.size.width.into(),
            height: b.size.height.into(),
            maximized: matches!(state, WindowBounds::Maximized(_)),
        })
    }
}

#[cfg(all(debug_assertions, feature = "hot-reload"))]
pub(super) fn save_hmr_window(window: &Window) {
    if let Some(geometry) = Geometry::capture(window)
        && let Ok(bytes) = serde_json::to_vec(&geometry)
        && let Err(error) = config::write_atomic_sync(&PathBuf::from(HMR_WINDOW), &bytes)
    {
        eprintln!("[hmr] {error}");
    }
}

// Только эти поля могут попасть в файл. В частности, серверов и токенов в нём нет.
macro_rules! preferences {
    ($($name:ident: $ty:ty),* $(,)?) => {
        #[derive(Default, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        pub(super) struct State {
            geometry: Option<Geometry>,
            pub section: String,
            $(#[serde(skip_serializing_if = "Option::is_none")]
            $name: Option<$ty>,)*
        }
        impl State {
            pub fn apply(&self, c: &mut AppConfig) {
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
    // У окна GPUI и его stdio-моста общий токен. Ротация не меняет профиль Tauri.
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

    fn path() -> Option<PathBuf> {
        Some(paths::config_dir()?.join(".minissh_gpui.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn bounds(
        &self,
        config: Option<&AppConfig>,
        cx: &App,
    ) -> (WindowBounds, Option<DisplayId>) {
        let saved = self.geometry;
        #[cfg(all(debug_assertions, feature = "hot-reload"))]
        let saved = std::fs::read(HMR_WINDOW)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Geometry>(&bytes).ok())
            .filter(|g| g.width >= 780. && g.height >= 520.)
            .or(saved);
        let saved = saved.or_else(|| {
            let c = config?;
            if !paths::config_path()?.is_file() {
                return None;
            }
            // В Tauri используются физические пиксели.
            #[cfg(windows)]
            let scale =
                unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() }.max(96) as f32 / 96.;
            #[cfg(not(windows))]
            let scale = 1.;
            Some(Geometry {
                x: c.x as f32 / scale,
                y: c.y as f32 / scale,
                width: c.width as f32 / scale,
                height: c.height as f32 / scale,
                maximized: c.maximized,
            })
        });
        let Some(g) = saved else {
            return (
                WindowBounds::centered(None, size(px(1120.), px(760.)), cx),
                None,
            );
        };
        let mut origin = point(px(g.x), px(g.y));
        let mut dimensions = size(px(g.width.max(780.)), px(g.height.max(520.)));
        let displays = cx.displays();
        let center = Bounds::new(origin, dimensions).center();
        let display = displays
            .iter()
            .find(|d| d.bounds().contains(&center))
            .or_else(|| {
                displays
                    .iter()
                    .find(|d| d.bounds().contains(&point(px(g.x + 64.), px(g.y + 20.))))
            })
            .cloned();
        let missing = display.is_none();
        let display = display.or_else(|| cx.primary_display());
        if let Some(display) = &display {
            let work = display.visible_bounds();
            dimensions = dimensions.min(&work.size);
            if missing {
                origin = work.center() - (dimensions / 2.).into();
            } else {
                origin.x = origin.x.clamp(work.left(), work.right() - dimensions.width);
                origin.y = origin
                    .y
                    .clamp(work.top(), work.bottom() - dimensions.height);
            }
        }
        let bounds = Bounds::new(origin, dimensions);
        let bounds = if g.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        (bounds, display.map(|d| d.id()))
    }

    #[cfg(not(all(debug_assertions, feature = "hot-reload")))]
    fn observe(&mut self, w: &Window) -> bool {
        Geometry::capture(w).is_some_and(|g| self.geometry.replace(g) != Some(g))
    }

    pub(super) fn flush(&self) {
        if let Some(path) = Self::path()
            && let Ok(bytes) = serde_json::to_vec_pretty(self)
            && let Err(error) = config::write_atomic_sync(&path, &bytes)
        {
            eprintln!("GPUI: {error}");
        }
    }
}

impl Client {
    pub fn observe_preferences(window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(all(debug_assertions, feature = "hot-reload"))]
        {
            // Считываем итоговые границы после обработки событий перемещения и DPI.
            let mut pending = None;
            cx.observe_window_bounds(window, move |_, window, cx| {
                let task = cx.spawn_in(window, async move |_, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let _ = cx.update(|window, _| save_hmr_window(window));
                });
                drop(pending.replace(task));
            })
            .detach();
            cx.observe_window_activation(window, |_, w, _| {
                if !w.is_window_active() {
                    save_hmr_window(w);
                }
            })
            .detach();
        }
        #[cfg(not(all(debug_assertions, feature = "hot-reload")))]
        cx.observe_window_bounds(window, |this, w, cx| {
            if this.preferences.observe(w) {
                this.schedule_save(cx);
            }
        })
        .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            view.update(cx, |this, _| {
                if !this.settings_state.can_close() {
                    return false;
                }
                let pending = this.save_task.take().is_some();
                #[cfg(not(all(debug_assertions, feature = "hot-reload")))]
                let pending = this.preferences.observe(w) || pending;
                #[cfg(all(debug_assertions, feature = "hot-reload"))]
                save_hmr_window(w);
                if pending {
                    this.preferences.flush();
                }
                true
            })
            .unwrap_or(true)
        });
        cx.on_release(|this, _| {
            if this.save_task.is_some() {
                this.preferences.flush();
            }
        })
        .detach();
    }

    pub fn save_preferences(&mut self, cx: &mut Context<Self>) {
        if !self.config_error {
            self.preferences.capture(&self.config);
            config::update_runtime_config(|config| self.preferences.apply(config));
            self.schedule_save(cx);
        }
    }

    pub fn schedule_save(&mut self, cx: &mut Context<Self>) {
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
