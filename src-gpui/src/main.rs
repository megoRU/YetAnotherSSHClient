#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(all(debug_assertions, feature = "hot-reload"))]
mod hmr;

mod catalog;
#[cfg(windows)]
mod drag_out;
mod file_drag;
mod forwarding;
mod home;
mod instance;
mod mcp_tab;
mod notifications;
mod onboarding;
mod preferences;
mod remote;
mod s3_tab;
mod services;
mod settings;
mod shell;
mod transfer_sound;
mod ui;
mod updater;
mod wheel_motion;

use gpui::{prelude::*, *};
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
    scroll::{ScrollableElement, ScrollbarMode},
    slider::{SliderEvent, SliderState, SliderValue},
};
use remote::Remote;
use ui::{Resources, center, column, icon, os_icon, row};
use yassh_gpui::config::{self, AppConfig};

fn main() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "mcp") {
        yassh_gpui::mcp::stdio::run_with_config(|| {
            let mut config = config::load_snapshot()?;
            preferences::State::load(&mut config, false).ok()?;
            preferences::State::apply_mcp_token(&mut config);
            Some(config)
        });
        return;
    }
    yassh_gpui::logger::init(env!("CARGO_PKG_VERSION"));
    match instance::acquire() {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            yassh_gpui::logger::warn("Instance", &error.to_string());
            return;
        }
    }
    let runtime = tokio::runtime::Runtime::new().expect("Tokio");
    let handle = runtime.handle().clone();
    let backend = services::Backend::default();
    let app_backend = backend.clone();
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(move |cx| {
            cx.set_app_identity("com.yash.client", "YASSH Client");
            gpui_component::init(cx);
            remote::init_terminal_keys(cx);
            notifications::init(cx);
            #[cfg(windows)]
            handle.spawn_blocking(updater::cleanup_packages);
            cx.text_system()
                .add_fonts(include!(concat!(env!("OUT_DIR"), "/fonts.rs")))
                .expect("TTF");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let mut config = config::load_snapshot();
            let state = match config.as_mut().map(|c| preferences::State::load(c, true)).transpose() {
                Ok(state) => state.unwrap_or_default(),
                Err(error) => {
                    yassh_gpui::logger::warn("Preferences", &error);
                    config = None;
                    preferences::State::default()
                }
            };
            let (bounds, display_id) = state.bounds(config.as_ref(), cx);
            if let Some(c) = config.as_mut() {
                preferences::State::apply_mcp_token(c);
            }
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    app_id: Some("com.yash.client".into()),
                    display_id,
                    window_min_size: Some(preferences::MIN_SIZE),
                    #[cfg(target_os = "macos")]
                    titlebar: Some(TitlebarOptions {
                        // GPUI takes the top inset of the 14 pt AppKit buttons.
                        traffic_light_position: Some(point(
                            px(12.),
                            (shell::TITLE_BAR_HEIGHT - px(14.)) / 2.,
                        )),
                        ..gpui_component::TitleBar::title_bar_options()
                    }),
                    #[cfg(target_os = "linux")]
                    window_decorations: Some(WindowDecorations::Client),
                    #[cfg(target_os = "linux")]
                    window_background: WindowBackgroundAppearance::Transparent,
                    ..gpui_component::TitleBar::window_options()
                },
                move |window, cx| {
                    #[cfg(all(windows, debug_assertions, feature = "hot-reload"))]
                    hmr::set_window_icon(window);
                    window.set_window_title(concat!(
                        "YetAnotherSSHClient · ",
                        env!("CARGO_PKG_VERSION"),
                        " · GPUI"
                    ));
                    let view =
                        cx.new(|cx| Client::new(handle, config, state, app_backend, window, cx));
                    file_drag::install(window, view.downgrade());
                    if !view.read(cx).config_error {
                        window.on_next_frame(|_, _| updater::ready());
                    }
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
    runtime.block_on(async {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), backend.shutdown()).await;
    });
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    #[cfg(all(debug_assertions, feature = "hot-reload"))]
    if hmr::restart_requested() {
        std::process::exit(75);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Welcome(u8),
    Home,
    Settings(usize),
    Remote(usize),
}

struct Client {
    runtime: tokio::runtime::Handle,
    config: AppConfig,
    preferences: preferences::State,
    save_task: Option<Task<()>>,
    config_error: bool,
    notifications: notifications::Notifications,
    ui: Resources,
    page: Page,
    title_bar_drag_pending: bool,
    tab_shortcuts_blocked: bool,
    search: Entity<InputState>,
    sidebar_search: Entity<InputState>,
    remotes: std::collections::BTreeMap<usize, Remote>,
    s3_tabs: std::collections::BTreeMap<usize, s3_tab::S3Tab>,
    inactive_forms: std::collections::BTreeMap<usize, remote::InactiveForm>,
    ssh_monitor: Option<remote::ActiveMonitor>,
    forwards: std::collections::BTreeMap<usize, forwarding::ForwardTab>,
    mcp_tabs: std::collections::BTreeMap<usize, mcp_tab::McpTab>,
    local_tabs: std::collections::BTreeMap<usize, remote::LocalTab>,
    next_tab: usize,
    tab_order: Vec<usize>,
    tab_drag: Option<shell::TabDrag>,
    tab_strip: shell::TabStrip,
    home_state: home::HomeState,
    settings_page: usize,
    settings_state: settings::SettingsState,
    volume: Entity<SliderState>,
    services: services::Services,
}

fn input(
    value: String,
    masked: bool,
    window: &mut Window,
    cx: &mut Context<Client>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(value)
            .masked(masked)
    })
}

#[derive(IntoElement)]
struct TextInput {
    state: Entity<InputState>,
    input: Input,
    disabled: bool,
}

impl TextInput {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn readonly(mut self, readonly: bool) -> Self {
        self.input = self.input.readonly(readonly);
        self
    }
}

impl Styled for TextInput {
    fn style(&mut self) -> &mut StyleRefinement {
        self.input.style()
    }
}

impl RenderOnce for TextInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = !self.disabled && self.state.read(cx).has_selection_focus(window, cx);
        let mut input = self.input.disabled(self.disabled).focus_bordered(false);
        let mut frame = div().relative().w_full().min_w_0();
        if focused {
            let accent = Theme::global(cx).ring;
            let width = px(3.);
            // GPUI expands a shadow without increasing its corner radius.
            // Keep the focus ring concentric with the input, as in App.css.
            let style = input.style();
            let radius = style
                .corner_radii
                .top_left
                .unwrap_or_default()
                .to_pixels(window.rem_size());
            frame = frame.child(
                div()
                    .absolute()
                    .top(-width)
                    .bottom(-width)
                    .left(-width)
                    .right(-width)
                    .rounded(radius + width)
                    .border(width)
                    .border_color(accent.alpha(0.1))
                    .opacity(style.opacity.unwrap_or(1.)),
            );
            input = input.border_color(accent);
        }
        frame.child(input)
    }
}

impl Client {
    fn new(
        runtime: tokio::runtime::Handle,
        config: Option<AppConfig>,
        preferences: preferences::State,
        backend: services::Backend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(all(debug_assertions, feature = "hot-reload"))]
        hmr::init(cx, &runtime, window.window_handle(), cx.weak_entity());
        Self::observe_preferences(window, cx);
        Self::install_tab_shortcuts(window, cx);
        #[cfg(target_os = "linux")]
        cx.observe_button_layout_changed(window, |_, _, cx| cx.notify())
            .detach();
        let search = input(String::new(), false, window, cx);
        let sidebar_search = input(String::new(), false, window, cx);
        cx.subscribe(&sidebar_search, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.home_state.collapsed.clear();
            }
            cx.notify();
        })
        .detach();
        let volume = cx.new(|_| {
            SliderState::new()
                .default_value(config.as_ref().map_or(50., |c| c.sftp_sound_volume * 100.))
        });
        cx.subscribe(&volume, |this, _, event, cx| {
            if let SliderEvent::Change(SliderValue::Single(value)) = event {
                this.config.sftp_sound_volume = *value / 100.;
                this.save_preferences(cx);
                cx.notify();
            }
        })
        .detach();
        cx.observe_keystrokes(|this, event, _, cx| {
            if event.keystroke.key == "escape" && !this.notifications.modal_open() {
                this.dismiss_overlay(cx);
            }
        })
        .detach();
        let welcome = config.as_ref().is_some_and(|c| !c.is_onboarding_completed);
        let ui = Resources::load();
        let settings_page = ui
            .sections
            .iter()
            .position(|s| s.id == preferences.section)
            .unwrap_or_default();
        let mut client = Self {
            volume,
            preferences,
            save_task: None,
            runtime,
            config_error: config.is_none(),
            notifications: notifications::Notifications::new(cx),
            config: config.unwrap_or_default(),
            ui,
            title_bar_drag_pending: false,
            tab_shortcuts_blocked: false,
            page: if welcome {
                Page::Welcome(1)
            } else {
                Page::Home
            },
            search,
            sidebar_search,
            remotes: Default::default(),
            s3_tabs: Default::default(),
            inactive_forms: Default::default(),
            ssh_monitor: None,
            forwards: Default::default(),
            mcp_tabs: Default::default(),
            local_tabs: Default::default(),
            next_tab: 0,
            tab_order: Vec::new(),
            tab_drag: None,
            tab_strip: Default::default(),
            home_state: Default::default(),
            settings_page,
            settings_state: settings::SettingsState::new(window, cx),
            services: services::Services::new(backend, window, cx),
        };
        instance::watch(window, cx);
        client.sync_theme(window, cx);
        client.start_services(window, cx);
        client.check_backup_vault(window, cx);
        if client.config_error {
            client.notify_error("common.error", "gpui.issue", cx);
        }
        if std::env::var_os("YASSH_UPDATE_FAILED").is_some() {
            client.notify_error("settings.updates", "gpui.installFailed", cx);
        }
        client.start_update_checks(cx);
        client
    }

    fn sync_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let light = matches!(
            window.appearance(),
            WindowAppearance::Light | WindowAppearance::VibrantLight
        );
        self.ui.select(&self.config.theme, light);
        let mode = if self.ui.palette().name.contains("Light") {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        Theme::change(mode, Some(window), cx);
        let p = self.ui.palette();
        Theme::update(cx, |theme| {
            theme.scrollbar_mode = ScrollbarMode::Always;
            theme.tokens.scrollbar_thumb = Hsla::from(rgba(p.border)).into();
            theme.tokens.scrollbar_thumb_hover = Hsla::from(rgb(p.muted)).into();
        });
        let scrollbar = &mut gpui_base::Theme::global_mut(cx).scrollbar;
        let fixed_width = |style: gpui_base::ScrollbarThumbStyle| style.width(px(8.));
        let styles = scrollbar
            .styles()
            .clone()
            .thumb(fixed_width)
            .thumb_hover(fixed_width)
            .thumb_active(fixed_width);
        *scrollbar = scrollbar.clone().with_styles(styles);

        let theme = Theme::global_mut(cx);
        theme.font_family = self.config.ui_font_name.clone().into();
        theme.font_size = px(self.font());
        theme.foreground = rgb(p.text).into();
        theme.background = rgb(p.surface).into();
        theme.popover = rgb(p.surface).into();
        theme.popover_foreground = rgb(p.text).into();
        theme.accent = rgb(p.primary).into();
        theme.tokens.accent = theme.accent.into();
        theme.accent_foreground = rgb(0xffffff).into();
        theme.muted_foreground = rgb(p.muted).into();
        theme.input = rgba(p.border).into();
        theme.border = rgba(p.border).into();
        theme.ring = rgb(p.accent).into();
        self.settings_state.filter.update(cx, |s, cx| {
            s.set_placeholder(self.t("mcp.dangerSearchPlaceholder"), window, cx)
        });
        for field in [&self.search, &self.sidebar_search] {
            field.update(cx, |s, cx| {
                s.set_placeholder(self.t("common.search"), window, cx)
            });
        }
    }

    fn t(&self, key: &str) -> String {
        self.ui.translate(&self.config.language, key)
    }

    fn font(&self) -> f32 {
        self.config.ui_font_size.clamp(8, 24) as f32
    }

    fn small_font(&self, offset: f32) -> f32 {
        (self.font() - offset).max(10.)
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        text: impl IntoElement,
        active: bool,
    ) -> Stateful<Div> {
        let p = self.ui.palette();
        let (bg, fg) = if active {
            (p.primary, 0xffffff)
        } else {
            (p.hover, p.text)
        };
        let hover = Hsla::from(rgb(bg)).blend(
            rgba(if active {
                0x00000020
            } else {
                (p.text << 8) | 38
            })
            .into(),
        );
        Self::button_with_colors(id, text, rgb(bg), rgb(fg), hover)
    }

    fn button_with_colors(
        id: impl Into<ElementId>,
        text: impl IntoElement,
        background: Rgba,
        foreground: Rgba,
        hover: Hsla,
    ) -> Stateful<Div> {
        center()
            .id(id)
            .px(px(15.))
            .h(px(36.))
            .gap(px(8.))
            .rounded(px(8.))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(background)
            .text_color(foreground)
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(text)
    }
    fn surface(&self) -> Div {
        let p = self.ui.palette();
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(rgba(p.border))
            .bg(rgb(p.surface))
    }
    fn text_input(&self, state: &Entity<InputState>, padding: f32) -> TextInput {
        let p = self.ui.palette();
        let input = Input::new(state)
            .text_size(px(self.font()))
            .bg(rgb(p.surface))
            .rounded(px(6.))
            .px(px(padding))
            .min_h(px(self.font() * 1.5 + 2. * padding + 2.));
        TextInput {
            state: state.clone(),
            input,
            disabled: false,
        }
    }
    fn icon_button(
        &self,
        id: impl Into<ElementId>,
        name: &str,
        size: f32,
        label: String,
    ) -> Stateful<Div> {
        let focus = rgb(self.ui.palette().text);
        center()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
            })
            .focusable()
            .tab_stop(true)
            .focus_visible(move |d| d.border_2().border_color(focus))
            .rounded(px(6.))
            .size(px(28.))
            .cursor_pointer()
            .child(icon(name, size))
    }
}

impl Render for Client {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(all(debug_assertions, feature = "hot-reload"))]
        return hmr::render(Self::render_content, self, window, cx);
        #[cfg(not(all(debug_assertions, feature = "hot-reload")))]
        self.render_content(window, cx)
    }
}

impl Client {
    #[cfg_attr(all(debug_assertions, feature = "hot-reload"), inline(never))]
    fn render_content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.reveal_selected_tab(window);
        self.update_ssh_monitor(cx);
        self.services.backend.host.connected_servers(
            self.remotes
                .values()
                .filter_map(Remote::connected_server_id)
                .collect(),
        );
        let notification = self.notification_overlay(window, cx);
        let home_overlay = self.home_overlay(cx);
        let s3_overlay = self.s3_overlay(cx);
        let file_dialog = self.file_dialog_overlay(cx);
        let mcp_confirmation = self.mcp_confirmation(cx);
        let vault = self.vault_unlock_overlay(cx);
        let backup = self.backup_key_overlay(cx);
        self.tab_shortcuts_blocked = notification.is_some()
            || home_overlay.is_some()
            || s3_overlay.is_some()
            || file_dialog.is_some()
            || mcp_confirmation.is_some()
            || vault.is_some()
            || backup.is_some();
        let p = self.ui.palette();
        let body = match self.page {
            Page::Welcome(step) => self.onboarding(step, cx),
            Page::Home => self.home(window, cx),
            Page::Settings(index) => self.settings(index, cx),
            Page::Remote(tab) => self.session(tab, window, cx),
        };
        column()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(p.background))
            .text_color(rgb(p.text))
            .font_family(self.config.ui_font_name.clone())
            .text_size(px(self.font()))
            .line_height(relative(1.5))
            .when(self.accepts_external_file_drop(), |d| {
                d.on_drop(cx.listener(Self::drop_external_files_in_current_directory))
            })
            .child(self.title_bar(window, cx))
            .child(body)
            .children(home_overlay)
            .children(s3_overlay)
            .children(file_dialog)
            .children(mcp_confirmation)
            .children(vault)
            .children(backup)
            .children(notification)
            .children(self.toast_overlay(window, cx))
    }
}
