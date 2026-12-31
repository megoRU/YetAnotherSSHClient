use super::*;
use gpui_base::slider::{Slider, SliderIndicator, SliderThumb, SliderTrack};
use std::collections::HashSet;
mod actions;
mod backup;
mod integrations;
mod releases;
mod select;

fn is_json_path(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

#[derive(IntoElement)]
struct VolumeSlider {
    state: Entity<SliderState>,
    accent: Rgba,
    foreground: Rgba,
    label: String,
}

impl RenderOnce for VolumeSlider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fraction = self.state.read(cx).percentage().end;
        let focus = window
            .use_keyed_state(("volume-focus", self.state.entity_id()), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        Slider::new(&self.state)
            .track_focus(&focus)
            .accessibility_label(self.label)
            .w_full()
            .px(px(7.))
            .child(
                SliderTrack::new(&self.state)
                    .flex()
                    .items_center()
                    .w_full()
                    .h(px(24.))
                    .child(
                        SliderIndicator::new(&self.state)
                            .relative()
                            .w_full()
                            .h(px(6.))
                            .rounded_full()
                            .bg(Hsla::from(self.accent).opacity(0.2))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(fraction))
                                    .rounded_full()
                                    .bg(self.accent),
                            )
                            .child(
                                SliderThumb::new(&self.state)
                                    .absolute()
                                    .left(relative(fraction))
                                    .ml(px(-7.))
                                    .top(px(-4.))
                                    .size(px(14.))
                                    .rounded_full()
                                    .bg(self.accent)
                                    .cursor_pointer()
                                    .when(focused, |d| d.border_1().border_color(self.foreground)),
                            ),
                    ),
            )
    }
}

pub(super) struct SettingsState {
    extension: Entity<InputState>,
    expanded: bool,
    release_check: releases::ReleaseCheck,
    release_info: Option<updater::Release>,
    show_release_notes: bool,
    last_release_check: Option<std::time::Instant>,
    format: integrations::McpClientFormat,
    copied_format: Option<integrations::McpClientFormat>,
    copy_reset: Option<Task<()>>,
    danger_expanded: HashSet<String>,
    danger_search_collapsed: HashSet<String>,
    pub(super) filter: Entity<InputState>,
    sidebar: ScrollHandle,
    backup_busy: bool,
    vault_checking: bool,
    vault_locked: bool,
    vault_unlock_prompt: bool,
    recovery_input: Entity<InputState>,
    new_recovery_key: Option<String>,
}

impl SettingsState {
    pub fn new(w: &mut Window, cx: &mut Context<Client>) -> Self {
        let filter = input(String::new(), false, w, cx);
        cx.subscribe(&filter, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.settings_state.danger_search_collapsed.clear();
            }
            cx.notify();
        })
        .detach();
        let recovery_input = input(String::new(), true, w, cx);
        cx.subscribe_in(&recovery_input, w, |this, _, event, w, cx| {
            if this.settings_state.vault_unlock_prompt
                && matches!(event, InputEvent::PressEnter { .. })
            {
                this.unlock_backup(w, cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            filter,
            format: integrations::McpClientFormat::Claude,
            copied_format: None,
            copy_reset: None,
            danger_expanded: HashSet::new(),
            danger_search_collapsed: HashSet::new(),
            extension: cx.new(|cx| InputState::new(w, cx).placeholder(".css")),
            expanded: true,
            release_info: None,
            show_release_notes: false,
            last_release_check: None,
            release_check: if std::env::var_os("YASSH_UPDATE_FAILED").is_some() {
                releases::ReleaseCheck::Failed("gpui.installFailed")
            } else {
                Default::default()
            },
            sidebar: ScrollHandle::default(),
            backup_busy: false,
            vault_checking: false,
            vault_locked: false,
            vault_unlock_prompt: false,
            recovery_input,
            new_recovery_key: None,
        }
    }

    pub(super) fn has_available_update(&self) -> bool {
        self.release_info.is_some()
    }

    pub(super) fn can_close(&self) -> bool {
        !self.backup_busy
            && self.new_recovery_key.is_none()
            && !matches!(self.release_check, releases::ReleaseCheck::Installing)
    }
}

#[derive(IntoElement)]
struct SwitchTrack {
    on: bool,
    compact: bool,
    inactive: Rgba,
    active: Rgba,
}

struct Motion {
    start: std::time::Instant,
    from: f32,
    to: f32,
}

impl RenderOnce for SwitchTrack {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Each control's parent ID scopes its animation, including individual MCP rules.
        let now = std::time::Instant::now();
        let target = if self.on { 1. } else { 0. };
        let state = window.use_keyed_state("switch-motion", cx, |_, _| {
            std::cell::RefCell::new(Motion {
                start: now,
                from: target,
                to: target,
            })
        });
        let mut motion = state.read(cx).borrow_mut();
        let t = (now.duration_since(motion.start).as_secs_f32() / 0.18).min(1.);
        let position = motion.from + (motion.to - motion.from) * (t * t * (3. - 2. * t));
        if motion.to != target {
            *motion = Motion {
                start: now,
                from: position,
                to: target,
            };
        }
        if (target - position).abs() > 0.0001 {
            window.request_animation_frame();
        }
        let mix = |a: f32, b: f32| a + (b - a) * position;
        let (a, b) = (self.inactive, self.active);
        let color = Rgba {
            r: mix(a.r, b.r),
            g: mix(a.g, b.g),
            b: mix(a.b, b.b),
            a: mix(a.a, b.a),
        };
        let (width, height) = if self.compact { (36., 20.) } else { (44., 22.) };
        row()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .rounded_full()
            .bg(color)
            .child(
                div()
                    .size(px(height - 6.))
                    .ml(px(3. + (width - height) * position))
                    .rounded_full()
                    .bg(rgb(0xffffff))
                    .shadow_sm(),
            )
    }
}

impl Client {
    fn switch_track(&self, on: bool, compact: bool) -> Div {
        let p = self.ui.palette();
        row().flex_none().child(SwitchTrack {
            on,
            compact,
            inactive: rgba(if compact { 0x94a3b866 } else { p.border }),
            active: rgb(p.accent),
        })
    }

    pub fn switch(&self, on: bool) -> Div {
        self.switch_track(on, false)
    }

    pub fn setting_control(&self, key: &str, cx: &Context<Self>) -> AnyElement {
        let c = &self.config;
        let p = self.ui.palette();
        let theme_options = || {
            [
                ("Auto", "settings.themeAuto"),
                ("Light", "settings.themeLight"),
                ("Dark", "settings.themeDark"),
                ("Gruvbox Light", "settings.themeGruvboxLight"),
                ("Gruvbox Dark", "settings.themeGruvboxDark"),
                ("Windows Terminal", "settings.themeWindowsTerminal"),
            ]
        };
        let translated = |options: &[(&str, &str)]| {
            options
                .iter()
                .map(|(k, v)| (k.to_string(), self.t(v)))
                .collect::<Vec<_>>()
        };
        let field = key.to_owned();
        let choice = match key {
            "language" => Some((
                c.language.clone(),
                [("ru", "Русский"), ("en", "English"), ("sov", "Советский")]
                    .map(|(k, v)| (k.into(), v.into()))
                    .to_vec(),
            )),
            "theme" => Some((c.theme.clone(), translated(&theme_options()))),
            "terminalTheme" => {
                let mut options = translated(&theme_options());
                options.insert(
                    0,
                    (
                        "Interface".into(),
                        self.t("settings.terminalThemeInterface"),
                    ),
                );
                Some((c.terminal_theme.clone(), options))
            }
            "uiFontName" | "terminalFontName" => {
                let ui = key == "uiFontName";
                let opts = self
                    .ui
                    .families
                    .iter()
                    .filter(|v| {
                        !ui || matches!(v.as_str(), "Inter" | "JetBrains Mono" | "Fira Mono")
                    })
                    .map(|v| (v.clone(), v.clone()))
                    .collect();
                Some((
                    if ui {
                        c.ui_font_name.clone()
                    } else {
                        c.terminal_font_name.clone()
                    },
                    opts,
                ))
            }
            "serverCardSize" => Some((
                c.server_card_size.clone(),
                translated(&[
                    ("standard", "settings.serverCardSizeStandard"),
                    ("medium", "settings.serverCardSizeMedium"),
                    ("compact", "settings.serverCardSizeCompact"),
                ]),
            )),
            "sidebarPosition" => Some((
                c.sidebar_position.clone(),
                translated(&[
                    ("left", "settings.sidebarPositionLeft"),
                    ("right", "settings.sidebarPositionRight"),
                ]),
            )),
            "terminalScrollback" => Some((
                c.terminal_scrollback.to_string(),
                [
                    ("5000", "5 000"),
                    ("10000", "10 000 ⭐"),
                    ("20000", "20 000"),
                    ("50000", "50 000"),
                ]
                .map(|(k, v)| (k.into(), v.into()))
                .to_vec(),
            )),
            _ => None,
        };
        if let Some((value, opts)) = choice {
            return self
                .select(key, 220., &value, opts, cx, move |this, v, w, cx| {
                    let c = &mut this.config;
                    match field.as_str() {
                        "language" => c.language = v,
                        "theme" => c.theme = v,
                        "terminalTheme" => c.terminal_theme = v,
                        "uiFontName" => c.ui_font_name = v,
                        "terminalFontName" => c.terminal_font_name = v,
                        "serverCardSize" => c.server_card_size = v,
                        "sidebarPosition" => c.sidebar_position = v,
                        "terminalScrollback" => {
                            if let Ok(n) = v.parse() {
                                c.terminal_scrollback = n;
                            }
                        }
                        _ => {}
                    }
                    if matches!(field.as_str(), "theme" | "uiFontName" | "language") {
                        this.sync_theme(w, cx);
                    }
                    this.save_preferences(cx);
                })
                .into_any_element();
        }
        let number = match key {
            "uiFontSize" => Some((c.ui_font_size, 8, 24)),
            "terminalFontSize" => Some((c.terminal_font_size, 8, 32)),
            "terminalScrollSensitivity" => Some((c.terminal_scroll_sensitivity, 1, 10)),
            _ => None,
        };
        if let Some((n, min, max)) = number {
            let step = |glyph: &'static str, delta: i16| {
                let field = field.clone();
                let hover = Hsla::from(rgb(p.hover)).blend(rgba((p.text << 8) | 24).into());
                self.icon_button(SharedString::from(format!("{key}-{glyph}")), glyph, 16.,
                    self.t(if delta < 0 { "settings.decrease" } else { "settings.increase" }))
                    .size(px(32.))
                    .when(delta < 0, |d| d.rounded_r(px(0.)))
                    .when(delta > 0, |d| d.rounded_l(px(0.)))
                    .hover(move |d| d.bg(hover))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        let v = n.saturating_add_signed(delta).clamp(min, max);
                        match field.as_str() {
                            "uiFontSize" => {
                                this.config.ui_font_size = v;
                                this.sync_theme(w, cx);
                            }
                            "terminalFontSize" => this.config.terminal_font_size = v,
                            _ => this.config.terminal_scroll_sensitivity = v,
                        }
                        this.save_preferences(cx);
                        cx.notify();
                    }))
            };
            return self
                .surface()
                .flex()
                .flex_none()
                .items_center()
                .w(px(100.))
                .h(px(34.))
                .overflow_hidden()
                .child(step("minus", -1))
                .child(
                    center()
                        .flex_1()
                        .h_full()
                        .border_x_1()
                        .border_color(rgba(p.border))
                        .bg(rgb(p.surface))
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(13.))
                        .child(n.to_string()),
                )
                .child(step("plus", 1))
                .into_any_element();
        }
        let toggle: Option<(bool, fn(&mut AppConfig, bool))> = match key {
            "sidebarEnabled" => Some((c.sidebar_enabled, |c, v| c.sidebar_enabled = v)),
            "enableTerminalContextMenu" => Some((c.enable_terminal_context_menu, |c, v| {
                c.enable_terminal_context_menu = v
            })),
            "keywordHighlighting" => {
                Some((c.keyword_highlighting, |c, v| c.keyword_highlighting = v))
            }
            "activeTabColorEnabled" => Some((c.active_tab_color_enabled, |c, v| {
                c.active_tab_color_enabled = v
            })),
            "alwaysShowHoverOnInactiveTabs" => {
                Some((c.always_show_hover_on_inactive_tabs, |c, v| {
                    c.always_show_hover_on_inactive_tabs = v
                }))
            }
            "sftpSoundEnabled" => Some((c.sftp_sound_enabled, |c, v| c.sftp_sound_enabled = v)),
            "sftpFlashIcon" => Some((c.sftp_flash_icon, |c, v| c.sftp_flash_icon = v)),
            "sftpDeletePartialOnCancel" => Some((c.sftp_delete_partial_on_cancel, |c, v| {
                c.sftp_delete_partial_on_cancel = v
            })),
            _ => None,
        };
        if let Some((value, toggle)) = toggle {
            return self
                .switch(value)
                .id(SharedString::from(field))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    toggle(&mut this.config, !value);
                    this.save_preferences(cx);
                    cx.notify();
                }))
                .into_any_element();
        }
        if key == "sftpSoundVolume" {
            let v = c.sftp_sound_volume.clamp(0., 1.);
            return row()
                .gap(px(15.))
                .max_w(px(300.))
                .flex_1()
                .child(div().flex_1().child(VolumeSlider {
                    state: self.volume.clone(),
                    accent: rgb(p.accent),
                    foreground: rgb(p.text),
                    label: self.t("sftp.soundVolume"),
                }))
                .child(
                    div()
                        .min_w(px(40.))
                        .text_right()
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(self.small_font(1.)))
                        .child(format!("{:.0}%", v * 100.)),
                )
                .into_any_element();
        }
        if let Some(action) = self.action(key, cx) {
            return action;
        }
        match key {
            "settings.telemetrySend" => {
                return self
                    .switch(c.telemetry_enabled)
                    .id("telemetry-toggle")
                    .when(self.services.telemetry_busy || self.config_error, |d| {
                        d.opacity(0.55)
                    })
                    .when(!self.services.telemetry_busy && !self.config_error, |d| {
                        d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_telemetry(!this.config.telemetry_enabled, cx)
                        }))
                    })
                    .into_any_element();
            }
            "mcp.enableNow" => {
                return self
                    .switch(c.mcp_enabled)
                    .id("mcp-toggle")
                    .when(self.services.mcp_busy || self.config_error, |d| {
                        d.opacity(0.55)
                    })
                    .when(!self.services.mcp_busy && !self.config_error, |d| {
                        d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_mcp(!this.config.mcp_enabled, cx)
                        }))
                    })
                    .into_any_element();
            }
            _ => div().into_any_element(),
        }
    }

    pub fn settings(&self, index: usize, cx: &Context<Self>) -> Div {
        let p = self.ui.palette();
        let (accent, hover) = (p.accent, p.hover);
        let mut sidebar = column().flex_none().px(px(12.)).py(px(20.)).child(
            row()
                .gap(px(10.))
                .px(px(8.))
                .pb(px(16.))
                .child(
                    center()
                        .size(px(32.))
                        .rounded(px(8.))
                        .bg(rgb(accent))
                        .text_color(rgb(0xffffff))
                        .child(icon("settings", 18.)),
                )
                .child(
                    div()
                        .text_size(px(self.font() * 1.05))
                        .font_weight(FontWeight::BOLD)
                        .child(self.t("settings.title")),
                ),
        );
        for (i, s) in self.ui.sections.iter().enumerate() {
            if let Some(category) = &s.category {
                sidebar = sidebar.child(
                    row()
                        .when(i > 0, |d| d.mt(px(10.)))
                        .mb(px(4.))
                        .px(px(12.))
                        .gap(px(10.))
                        .text_size(px((self.font() * 0.9).max(11.)))
                        .line_height(relative(1.4))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(self.t(category).to_uppercase())
                        .child(div().flex_1().h(px(1.)).bg(rgba(p.border))),
                );
            }
            let active = i == index;
            let foreground = rgb(if active { 0xffffff } else { p.muted });
            sidebar = sidebar.child(
                row()
                    .id((if active { "section-active" } else { "section" }, i))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|d| d.border_1().border_color(foreground))
                    .px(px(12.))
                    .py(px(7.))
                    .mb(px(2.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(foreground)
                    .when(active, |d| d.bg(rgb(p.primary)))
                    .when(!active, |d| d.hover(move |d| d.bg(rgb(hover))))
                    .child(icon(&s.icon, 18.).text_color(foreground))
                    .child(
                        div()
                            .truncate()
                            .text_color(foreground)
                            .child(self.t(&s.title)),
                    )
                    .when(
                        (s.id == "about" && self.settings_state.has_available_update())
                            || (s.id == "mcp" && self.config.mcp_enabled)
                            || (s.id == "openai-tunnel"
                                && self
                                    .services
                                    .tunnel_status
                                    .as_ref()
                                    .is_some_and(|status| status.enabled)),
                        |d| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .size(px(8.))
                                    .rounded_full()
                                    .flex_none()
                                    .bg(rgb(if s.id == "about" {
                                        if active { 0xffffff } else { p.update_indicator() }
                                    } else {
                                        0x2ea44f
                                    })),
                            )
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_page = i;
                        this.preferences.section = this.ui.sections[i].id.clone();
                        this.schedule_save(cx);
                        this.page = Page::Settings(i);
                        cx.notify();
                    })),
            );
        }
        let sidebar = div()
            .id("settings-tabs")
            .relative()
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.settings_state.sidebar)
            .bg(rgb(p.surface))
            .border_r_1()
            .border_color(rgba(p.border))
            .child(sidebar)
            .vertical_scrollbar(&self.settings_state.sidebar);
        let section = &self.ui.sections[index];
        let hint = |s: String| {
            div()
                .text_color(rgb(p.muted))
                .line_height(relative(1.4))
                .text_size(px(self.small_font(1.)))
                .child(s)
        };
        let mut panel = div()
            .overflow_y_scrollbar()
            .id(("settings-panel", index))
            .flex_1()
            .min_w_0()
            .px(px(40.))
            .pt(px(32.))
            .pb(px(60.))
            .child(
                div()
                    .pb(px(24.))
                    .mb(px(8.))
                    .border_b_1()
                    .border_color(rgba(p.border))
                    .child(
                        div()
                            .text_size(px(self.font() + 2.))
                            .font_weight(FontWeight::BOLD)
                            .mb(px(6.))
                            .child(self.t(&section.heading)),
                    )
                    .children(section.subtitle.as_ref().map(|s| hint(self.t(s))))
                    .when(section.id == "openai-tunnel", |d| {
                        d.child(self.tunnel_setup())
                    }),
            );
        let rows: Vec<_> = section
            .rows
            .iter()
            .filter(|r| match section.id.as_str() {
                "mcp" => r.label == "mcp.enableNow",
                "openai-tunnel" => false,
                _ => r.field.as_deref() != Some("sidebarPosition") || self.config.sidebar_enabled,
            })
            .collect();
        for (i, r) in rows.iter().enumerate() {
            let field = r.field.as_ref().unwrap_or(&r.label);
            if r.shortcut.is_some() && (i == 0 || r.label == "settings.searchHistory") {
                let (glyph, title) = if i == 0 {
                    ("app-window", "settings.appShortcutsHeading")
                } else {
                    ("terminal", "settings.terminalShortcutsHeading")
                };
                panel = panel.child(
                    row()
                        .gap(px(8.))
                        .mt(px(if i == 0 { 20. } else { 44. }))
                        .mb(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(self.font() * 1.05))
                        .child(icon(glyph, 18.).text_color(rgb(accent)))
                        .child(self.t(title)),
                );
            }
            let control = if let Some(s) = &r.shortcut {
                self.surface()
                    .rounded(px(6.))
                    .bg(rgb(hover))
                    .px(px(10.))
                    .py(px(4.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(self.small_font(2.)))
                    .child(s.clone())
                    .into_any_element()
            } else {
                self.setting_control(field, cx)
            };
            panel = panel.child(
                row()
                    .gap(px(24.))
                    .min_h(px(64.))
                    .py(px(18.))
                    .when(field == "keywordHighlighting", |d| d.items_start())
                    .when(
                        (i + 1 < rows.len() && rows[i + 1].label != "settings.searchHistory")
                            || (section.id == "mcp" && self.config.mcp_enabled),
                        |d| d.border_b_1().border_color(rgba(p.border)),
                    )
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.t(&r.label)),
                            )
                            .children(r.hint.as_ref().map(|s| hint(self.t(s))))
                            .when(field == "keywordHighlighting", |d| {
                                d.child(self.keyword_colors())
                            })
                            .when(field == "mcp.enableNow", |d| {
                                let status = self.services.mcp_status.as_ref();
                                let key = match status.map(|s| s.state) {
                                    Some(yassh_gpui::mcp::ServerState::Running) => {
                                        "mcp.statusRunning"
                                    }
                                    Some(yassh_gpui::mcp::ServerState::Failed) => {
                                        "mcp.statusFailed"
                                    }
                                    _ if self.config.mcp_enabled => "mcp.statusStarting",
                                    _ => "mcp.statusDisabled",
                                };
                                let running =
                                    self.config.mcp_enabled && status.is_some_and(|s| s.running);
                                let description = status
                                    .and_then(|s| s.error.as_deref())
                                    .filter(|_| self.config.mcp_enabled)
                                    .unwrap_or(key);
                                d.child(
                                    row()
                                        .gap(px(8.))
                                        .when(running, |d| {
                                            d.child(
                                                div()
                                                    .flex_none()
                                                    .size(px(8.))
                                                    .rounded_full()
                                                    .bg(rgb(0x2ea44f)),
                                            )
                                        })
                                        .child(hint(self.t(description))),
                                )
                            }),
                    )
                    .child(control),
            );
        }
        if section.id == "about" {
            let info = || column().flex_1().min_w_0().gap(px(4.));
            let heading = row()
                .gap(px(8.))
                .flex_wrap()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(self.font() * 1.2))
                        .child("YetAnotherSSHClient"),
                )
                .child(
                    hint(concat!("v", env!("CARGO_PKG_VERSION")).into())
                        .text_size(px((self.font() * 0.95).max(10.)))
                        .font_weight(FontWeight::MEDIUM),
                );
            return div().flex().flex_1().min_h_0().child(sidebar).child(
                panel
                    .child(
                        row()
                            .gap(px(24.))
                            .py(px(16.))
                            .border_b_1()
                            .border_color(rgba(p.border))
                            .child(info().child(heading).child(hint(self.release_status())))
                            .child(self.release_check_view(cx)),
                    )
                    .children(self.release_notes_view())
                    .child(
                        row()
                            .gap(px(24.))
                            .mt(px(16.))
                            .py(px(18.))
                            .child(
                                info()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child("GitHub"))
                                    .child(hint(self.t("settings.githubDesc"))),
                            )
                            .child(
                                self.button("github", "GitHub", false)
                                    .child(icon("external-link", 14.))
                                    .on_click(|_, _, cx| {
                                        cx.open_url("https://github.com/megoRU/YetAnotherSSHClient")
                                    }),
                            ),
                    ),
            );
        }
        panel = match section.id.as_str() {
            "file-associations" => panel.child(self.associations(cx)),
            "openai-tunnel" => panel.child(self.tunnel(cx)),
            "mcp" if self.config.mcp_enabled => panel.child(self.mcp_settings(cx)),
            "backup" => panel.children(self.backup_unlock(cx)).child(
                row()
                    .items_start()
                    .mt(px(12.))
                    .rounded(px(8.))
                    .py(px(12.))
                    .px(px(16.))
                    .gap(px(10.))
                    .bg(rgb(p.hover))
                    .child(icon("shield-alert", 18.).text_color(rgb(accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(hint(self.t("settings.backupRestoreNotice"))),
                    ),
            ),
            _ => panel,
        };
        div().flex().flex_1().min_h_0().child(sidebar).child(panel)
    }
}
