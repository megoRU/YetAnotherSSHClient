#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(all(debug_assertions, feature = "hot-reload"))]
mod hmr;

mod home;
mod onboarding;
mod remote;
mod settings;
mod shell;
mod ui;

use gpui::{prelude::*, *};
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
    slider::{SliderEvent, SliderState, SliderValue},
};
use remote::Remote;
use ui::{Resources, center, column, icon, os_icon, row};
use yassh_gpui::config::{self, AppConfig};

fn main() {
    let runtime = tokio::runtime::Runtime::new().expect("Tokio");
    let handle = runtime.handle().clone();
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(move |cx| {
            gpui_component::init(cx);
            #[cfg(all(debug_assertions, feature = "hot-reload"))]
            hmr::init(cx, &handle);
            cx.text_system()
                .add_fonts(include!(concat!(env!("OUT_DIR"), "/fonts.rs")))
                .expect("TTF");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let bounds = WindowBounds::centered(None, size(px(1120.), px(760.)), cx);
            #[cfg(all(debug_assertions, feature = "hot-reload"))]
            let bounds = hmr::load_bounds(cx).unwrap_or(bounds);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    window_min_size: Some(size(px(780.), px(520.))),
                    ..gpui_component::TitleBar::window_options()
                },
                move |window, cx| {
                    window.set_window_title(concat!(
                        "YetAnotherSSHClient · ",
                        env!("CARGO_PKG_VERSION"),
                        " · GPUI"
                    ));
                    let view = cx.new(|cx| Client::new(handle, window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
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
    config_error: bool,
    ui: Resources,
    page: Page,
    search: Entity<InputState>,
    sidebar_search: Entity<InputState>,
    remotes: std::collections::BTreeMap<usize, Remote>,
    next_tab: usize,
    home_state: home::HomeState,
    dropdown: Option<String>,
    settings_page: usize,
    volume: Entity<SliderState>,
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

impl Client {
    fn new(runtime: tokio::runtime::Handle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        #[cfg(all(debug_assertions, feature = "hot-reload"))]
        hmr::track_bounds(window, cx);
        let config = config::load_snapshot();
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
                cx.notify();
            }
        })
        .detach();
        cx.observe_keystrokes(|this, event, _, cx| {
            if event.keystroke.key == "escape" {
                this.dismiss_overlay(cx);
            }
        })
        .detach();
        let welcome = config.as_ref().is_some_and(|c| !c.is_onboarding_completed);
        let mut client = Self {
            volume,
            runtime,
            config_error: config.is_none(),
            config: config.unwrap_or_default(),
            ui: Resources::load(),
            page: if welcome {
                Page::Welcome(1)
            } else {
                Page::Home
            },
            search,
            sidebar_search,
            remotes: Default::default(),
            next_tab: 0,
            home_state: Default::default(),
            dropdown: None,
            settings_page: 0,
        };
        client.sync_theme(window, cx);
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
        let theme = Theme::global_mut(cx);
        theme.font_family = self.config.ui_font_name.clone().into();
        theme.font_size = px(self.font());
        theme.foreground = rgb(p.text).into();
        theme.background = rgb(p.surface).into();
        theme.muted_foreground = rgb(p.muted).into();
        theme.input = rgba(p.border).into();
        theme.border = rgba(p.border).into();
        theme.ring = rgb(p.accent).into();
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

    fn button(
        &self,
        id: impl Into<ElementId>,
        text: impl IntoElement,
        active: bool,
    ) -> Stateful<Div> {
        let p = self.ui.palette();
        let (bg, fg) = if active {
            (p.accent, 0xffffff)
        } else {
            (p.hover, p.text)
        };
        let hover = Hsla::from(rgb(bg)).blend(
            rgba(if active {
                0xffffff18
            } else {
                (p.text << 8) | 38
            })
            .into(),
        );
        center()
            .id(id)
            .px(px(15.))
            .h(px(36.))
            .gap(px(8.))
            .rounded(px(8.))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(rgb(bg))
            .text_color(rgb(fg))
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
    fn text_input(&self, state: &Entity<InputState>, padding: f32) -> Input {
        let p = self.ui.palette();
        Input::new(state)
            .text_size(px(self.font()))
            .bg(rgb(p.surface))
            .rounded(px(6.))
            .px(px(padding))
            .min_h(px(self.font() * 1.5 + 2. * padding + 2.))
    }
    fn icon_button(&self, id: impl Into<ElementId>, name: &str, size: f32) -> Stateful<Div> {
        center()
            .id(id)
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
            .child(self.title_bar(window, cx))
            .child(body)
            .children(self.home_overlay(cx))
    }
}
