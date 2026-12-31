use super::*;
use gpui_component::ElementExt;
use std::{cell::Cell, rc::Rc};

pub(super) const TITLE_BAR_HEIGHT: Pixels = px(52.);
pub(super) const CONTROL_SIZE: Pixels = px(36.);
pub(super) const CONTROL_RADIUS: Pixels = px(9.);

impl Client {
    pub fn title_bar(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = if matches!(self.page, Page::Remote(tab) if self.local_tabs.contains_key(&tab)
            || self.remotes.get(&tab).is_some_and(Remote::is_ssh_tab))
        {
            self.ssh_ui_palette(window)
        } else {
            self.ui.palette()
        };
        let (surface, hover, text, muted, primary) =
            (p.surface, p.hover, p.text, p.muted, p.primary);
        let welcome = matches!(self.page, Page::Welcome(_));
        let mac = cfg!(target_os = "macos");
        // A compositor can insist on its own frame even when we request client decorations.
        #[cfg(target_os = "linux")]
        let layout = (!window.is_fullscreen()
            && matches!(window.window_decorations(), Decorations::Client { .. }))
        .then(|| {
            cx.button_layout()
                .unwrap_or_else(WindowButtonLayout::linux_default)
        });
        let mut bar = row()
            .h(TITLE_BAR_HEIGHT)
            .flex_none()
            .pl(px(if mac && !window.is_fullscreen() {
                92.
            } else {
                16.
            }))
            .gap(px(8.))
            .text_color(rgb(text))
            .bg(rgb(p.background).blend(rgb(surface).alpha(0.4)));
        #[cfg(target_os = "linux")]
        if let Some(layout) = layout {
            bar = bar.children(self.linux_window_controls(layout.left, window, p));
        }
        let mut tab_count = 0;
        if !welcome {
            let mut titles: Vec<_> = self
                .remotes
                .iter()
                .map(|(&tab, remote)| (tab, remote.title(self, cx)))
                .chain(
                    self.forwards
                        .iter()
                        .map(|(&tab, forward)| (tab, forward.title(self))),
                )
                .chain(
                    self.s3_tabs
                        .iter()
                        .map(|(&tab, s3)| (tab, s3.title(self, cx))),
                )
                .chain(self.mcp_tabs.iter().map(|(&tab, mcp)| (tab, mcp.title())))
                .chain(
                    self.local_tabs
                        .keys()
                        .map(|&tab| (tab, self.t("localTerminal.tabTitle"))),
                )
                .collect();
            titles.sort_unstable_by_key(|(tab, _)| *tab);
            tab_count = titles.len();
            let mut tabs = row()
                .id("tabs")
                .role(Role::TabList)
                .min_w_0()
                .gap(px(8.))
                .overflow_x_scroll();
            for (tab, title) in titles {
                let active = self.page == Page::Remote(tab);
                let colored = active && self.config.active_tab_color_enabled;
                let close_label = self.t("settings.closeTab").replace("{name}", &title);
                tabs = tabs.child(
                    row()
                        .id(("tab", tab))
                        .role(Role::Tab)
                        .aria_selected(active)
                        .aria_label(title.clone())
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|d| {
                            d.border_2()
                                .border_color(rgb(if colored { 0xffffff } else { text }))
                        })
                        .h(CONTROL_SIZE)
                        .max_w(px(500.))
                        .min_w(px(104.))
                        .gap(px(8.))
                        .px(px(12.))
                        .rounded(CONTROL_RADIUS)
                        .text_size(px(self.small_font(1.)))
                        .cursor_pointer()
                        .text_color(rgb(if active { text } else { muted }))
                        .when(self.config.always_show_hover_on_inactive_tabs, |d| {
                            d.bg(rgb(surface))
                        })
                        .when(active, |d| d.bg(rgb(hover)))
                        .when(colored, |d| d.bg(rgb(primary)).text_color(rgb(0xffffff)))
                        .when(!colored, |d| {
                            d.hover(move |d| d.bg(rgb(hover)).text_color(rgb(text)))
                        })
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.page = Page::Remote(tab);
                            this.focus_remote_tab(tab, w, cx);
                            cx.notify();
                        }))
                        .when(
                            !self.local_tabs.contains_key(&tab)
                                && self
                                    .s3_tabs
                                    .get(&tab)
                                    .is_none_or(|s3| s3.saved_profile().is_some()),
                            |row| {
                                let anchor = Rc::new(Cell::new(Point::default()));
                                let painted_anchor = anchor.clone();
                                row.on_prepaint(move |bounds, _, _| {
                                    painted_anchor.set(bounds.bottom_left());
                                })
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, _, _, cx| {
                                        this.show_forward_tab_menu(tab, anchor.get(), cx);
                                    }),
                                )
                            },
                        )
                        .child(div().min_w_0().truncate().child(title))
                        .child(
                            center()
                                .id(("close", tab))
                                .role(Role::Button)
                                .aria_label(close_label)
                                .focusable()
                                .tab_stop(true)
                                .focus_visible(|d| {
                                    d.opacity(1.).border_1().border_color(rgb(if colored {
                                        0xffffff
                                    } else {
                                        text
                                    }))
                                })
                                .size(px(20.))
                                .rounded(px(5.))
                                .opacity(0.6)
                                .hover(|d| d.opacity(1.).bg(rgba(0xffffff20)))
                                .child(icon("x", 16.))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    let active = this.page == Page::Remote(tab);
                                    this.close_remote(tab, cx);
                                    if active && let Page::Remote(next) = this.page {
                                        this.focus_remote_tab(next, window, cx);
                                    }
                                })),
                        ),
                );
            }
            if tab_count > 0 {
                bar = bar.child(ui::title_logo()).child(tabs.ml(px(8.)));
            }
        }
        bar = bar.child(
            row()
                .flex_1()
                .min_w(px(48.))
                .h_full()
                .gap(px(8.))
                .window_control_area(WindowControlArea::Drag)
                .when(tab_count == 0, |d| {
                    d.child(ui::title_logo())
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(17.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("YASSH"),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(muted))
                                .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                        )
                })
                .when(!cfg!(windows), |d| {
                    // Starting a native move on mouse-down can swallow the second click.
                    d.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, w, _| {
                            this.title_bar_drag_pending = event.click_count == 1;
                            if event.click_count == 2 {
                                if cfg!(target_os = "macos") {
                                    w.titlebar_double_click();
                                } else if w.window_controls().maximize {
                                    w.zoom_window();
                                }
                            }
                        }),
                    )
                    .on_mouse_down_out(cx.listener(|this, _, _, _| {
                        this.title_bar_drag_pending = false;
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.title_bar_drag_pending = false),
                    )
                    .on_mouse_move(cx.listener(
                        |this, event: &MouseMoveEvent, w, _| {
                            let pending = std::mem::take(&mut this.title_bar_drag_pending);
                            if pending && event.dragging() {
                                w.start_window_move();
                            }
                        },
                    ))
                })
                .when(cfg!(target_os = "linux"), |d| {
                    d.on_mouse_down(MouseButton::Right, |event, w, _| {
                        if w.window_controls().window_menu {
                            w.show_window_menu(event.position);
                        }
                    })
                }),
        );
        if !welcome {
            let label_size = self.small_font(1.);
            // Сначала оставляем место вкладкам, затем показываем подписи кнопок.
            let tab_space = px(140.) * tab_count as f32;
            let narrow = tab_count > 0 && window.viewport_size().width < px(860.);
            let update_font = label_size.clamp(12., if narrow { 13. } else { 16. });
            let update = if self.page == Page::Home {
                self.title_bar_update(update_font, cx)
            } else {
                None
            };
            let show_dot = update.is_none() && self.settings_state.has_available_update();
            // Резервируем место под самый длинный статус, чтобы подписи не прыгали при загрузке.
            let update_space = if update.is_some() {
                px(60. + 17. * update_font)
            } else if show_dot {
                px(16.)
            } else {
                px(0.)
            };
            let navigation_space = px(440. + 24. * label_size) + update_space;
            let labels = window.viewport_size().width >= navigation_space + tab_space;
            let mut actions =
                row()
                    .flex_none()
                    .gap(px(8.))
                    .mr(px(if cfg!(windows) { 8. } else { 16. }))
                    .children(update);
            for (id, key, page) in [
                ("house", "tabs.home", Some(Page::Home)),
                ("terminal", "localTerminal.tabTitle", None),
                (
                    "settings",
                    "tabs.settings",
                    Some(Page::Settings(self.settings_page)),
                ),
            ] {
                let label = self.t(key);
                let indicator = id == "settings" && show_dot;
                let title = if page.is_none() {
                    self.t("localTerminal.title")
                } else if indicator {
                    format!("{label} · {}", self.release_status())
                } else {
                    label.clone()
                };
                let active = page == Some(self.page);
                let button = center()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(title)
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|d| d.border_2().border_color(rgb(text)))
                    .cursor_pointer()
                    .h(CONTROL_SIZE)
                    .rounded(CONTROL_RADIUS)
                    .gap(px(8.))
                    .bg(rgb(if active { hover } else { surface }))
                    .hover(move |d| d.bg(rgb(hover)))
                    .child(icon(id, if labels { 20. } else { 22. }))
                    .when(labels, |d| {
                        d.px(px(12.))
                            .text_size(px(label_size))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label)
                    })
                    .when(!labels, |d| d.w(CONTROL_SIZE))
                    .when(indicator, |d| {
                        let dot = div()
                            .flex_none()
                            .size(window.pixel_snap(px(8.)))
                            .rounded_full()
                            .bg(rgb(p.update_indicator()));
                        if labels {
                            d.child(dot)
                        } else {
                            d.relative().group("settings-update").child(
                                center()
                                    .absolute()
                                    .top_0()
                                    .right_0()
                                    .size(window.pixel_snap(px(12.)))
                                    .rounded_full()
                                    .bg(rgb(if active { hover } else { surface }))
                                    .group_hover("settings-update", move |d| d.bg(rgb(hover)))
                                    .child(dot),
                            )
                        }
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(page) = page {
                            this.page = page;
                            cx.notify();
                        } else {
                            this.open_local_terminal(window, cx);
                        }
                    }));
                actions = actions.child(button);
            }
            bar = bar.child(actions);
        }
        #[cfg(target_os = "linux")]
        if let Some(layout) = layout {
            bar = bar.children(
                self.linux_window_controls(layout.right, window, p)
                    .map(|d| d.mr(px(8.))),
            );
        }
        if !mac && !cfg!(target_os = "linux") && !window.is_fullscreen() {
            let mut controls = row().h_full().flex_none();
            for (name, area) in [
                ("minimize", WindowControlArea::Min),
                (
                    if window.is_maximized() {
                        "restore"
                    } else {
                        "maximize"
                    },
                    WindowControlArea::Max,
                ),
                ("close", WindowControlArea::Close),
            ] {
                controls = controls.child(
                    center()
                        .id(name)
                        .role(Role::Button)
                        .aria_label(self.t(&format!("window.{name}")))
                        .w(px(46.))
                        .h_full()
                        .when(cfg!(windows), |d| d.window_control_area(area))
                        .when(!cfg!(windows), |d| {
                            d.on_click(move |_, w, _| match name {
                                "minimize" => w.minimize_window(),
                                "close" => w.remove_window(),
                                _ => w.zoom_window(),
                            })
                        })
                        .when(!window.is_window_active(), |d| d.text_color(rgb(muted)))
                        .hover(move |d| {
                            if name == "close" {
                                d.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff))
                            } else {
                                d.bg(rgb(hover)).text_color(rgb(text))
                            }
                        })
                        .child(icon(name, 16.)),
                );
            }
            bar = bar.child(controls);
        }
        bar
    }

    #[cfg(target_os = "linux")]
    fn linux_window_controls(
        &self,
        buttons: [Option<WindowButton>; MAX_BUTTONS_PER_SIDE],
        window: &Window,
        p: &ui::Palette,
    ) -> Option<Div> {
        let supported = window.window_controls();
        let mut controls = row().flex_none().gap(px(6.));
        let mut visible = false;
        for button in buttons.into_iter().flatten() {
            let name = match button {
                WindowButton::Minimize if !supported.minimize => continue,
                WindowButton::Maximize if !supported.maximize => continue,
                WindowButton::Maximize if window.is_maximized() => "restore",
                _ => button.id(),
            };
            visible = true;
            let (hover, text) = (p.hover, p.text);
            let circle = center().size(px(20.)).rounded_full();
            let glyph = if button == WindowButton::Close {
                circle
                    .bg(rgb(p.muted))
                    .text_color(rgb(p.background))
                    .group_hover(name, |d| d.bg(rgb(0xda4453)).text_color(rgb(0xffffff)))
                    .child(icon("linux-close", 16.))
            } else {
                circle
                    .text_color(rgb(p.muted))
                    .group_hover(name, move |d| d.bg(rgb(hover)).text_color(rgb(text)))
                    .child(icon(&format!("linux-{name}"), 16.))
            };
            controls = controls.child(
                center()
                    .id(name)
                    .group(name)
                    .role(Role::Button)
                    .aria_label(self.t(&format!("window.{name}")))
                    .size(CONTROL_SIZE)
                    .when(button == WindowButton::Close, |d| {
                        d.active(|d| d.opacity(0.75))
                    })
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(move |_, w, cx| {
                        cx.stop_propagation();
                        match button {
                            WindowButton::Minimize => w.minimize_window(),
                            WindowButton::Maximize => w.zoom_window(),
                            WindowButton::Close => w.remove_window(),
                        }
                    })
                    .child(glyph),
            );
        }
        visible.then_some(controls)
    }
}

impl Client {
    pub fn session(&self, tab: usize, w: &Window, cx: &Context<Self>) -> Div {
        let view = if let Some(local) = self.local_tabs.get(&tab) {
            local.view(tab, self, w, cx)
        } else if let Some(s3) = self.s3_tabs.get(&tab) {
            s3.view(tab, self, w, cx)
        } else if let Some(mcp) = self.mcp_tabs.get(&tab) {
            mcp.view(tab, self, cx)
        } else if let Some(forward) = self.forwards.get(&tab) {
            forward.view(tab, self, cx)
        } else {
            self.remotes[&tab].view(self, w, cx)
        };
        if !self.config.sidebar_enabled {
            return view;
        }
        let p = self.ui.palette();
        let right = self.config.sidebar_position == "right";
        let query = self.sidebar_search.read(cx).value().to_lowercase();
        let mut list = div()
            .overflow_y_scrollbar()
            .id("favorites")
            .flex_1()
            .min_h_0()
            .p(px(8.))
            .pr(gpui_base::Scrollbar::width());
        for (i, s) in self.config.favorites.iter().enumerate() {
            if !query.is_empty()
                && ![&s.name, &s.host, &s.user]
                    .iter()
                    .any(|v| v.to_lowercase().contains(&query))
            {
                continue;
            }
            let hover = p.hover;
            let glyph = if s.s3.is_some() {
                center().size(px(24.)).child(icon("box", 18.).text_color(rgb(p.accent))).into_any_element()
            } else if let Some(os) = s.os_pretty_name.as_deref().filter(|v| !v.is_empty()) {
                os_icon(os, 24.).into_any_element()
            } else {
                center()
                    .size(px(24.))
                    .child(icon("server", 16.).text_color(rgb(p.muted)))
                    .into_any_element()
            };
            list = list.child(
                row()
                    .id(("favorite", i))
                    .cursor_pointer()
                    .rounded(px(8.))
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(10.))
                    .my(px(2.))
                    .hover(move |d| d.bg(rgb(hover)))
                    .child(glyph)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .mb(px(2.))
                                    .text_size(px(self.font() * 1.05))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(if s.name.is_empty() {
                                        s.host.clone()
                                    } else {
                                        s.name.clone()
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .opacity(0.8)
                                    .text_color(rgb(p.muted))
                                    .text_size(px((self.font() * 0.85).max(10.)))
                                    .child(s.host.clone()),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.open_remote(Some(i), false, w, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            this.show_server_menu(i, e.position, cx);
                        }),
                    ),
            );
        }
        let sidebar = column()
            .w(px(260.))
            .flex_none()
            .border_color(rgba(p.border))
            .when(right, |d| d.border_l_1())
            .when(!right, |d| d.border_r_1())
            .child(
                div()
                    .p(px(16.))
                    .border_b_1()
                    .border_color(rgba(p.border))
                    .child(self.search_box(w, cx)),
            )
            .child(list);
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(right, |d| d.flex_row_reverse())
            .child(sidebar)
            .child(view)
    }
}
