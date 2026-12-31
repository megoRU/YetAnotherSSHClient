use super::*;
use gpui_component::{Sizable, spinner::Spinner, text::TextView};

impl ForwardTab {
    pub fn view(&self, tab: usize, client: &Client, cx: &Context<Client>) -> Div {
        if let Phase::Fingerprint(fingerprint) = &self.phase {
            return self.fingerprint_view(tab, fingerprint, client, cx);
        }
        let p = client.ui.palette();
        let active = matches!(self.phase, Phase::Active(_) | Phase::Stopping(_));
        let pending = matches!(self.phase, Phase::Starting(_) | Phase::Stopping(_));
        let locked = active || pending;
        let title = client.t("forward.title");
        let field = |key: &str, state: &Entity<InputState>, readonly: bool, padding: f32| {
            column().min_w_0().gap(px(4.)).child(client.t(key)).child(
                client
                    .text_input(state, padding)
                    .readonly(readonly)
                    .when(readonly, |input| input.opacity(0.6).cursor_not_allowed()),
            )
        };
        let split_row = |address, port| {
            row()
                .gap(px(15.))
                .items_start()
                .py(px(8.))
                .child(div().min_w_0().flex_1().child(address))
                .child(
                    div()
                        .w(px(160.))
                        .max_w(relative(0.45))
                        .flex_none()
                        .child(port),
                )
        };
        let fields = client
            .surface()
            .rounded(px(12.))
            .p(px(15.))
            .child(
                div()
                    .mb(px(10.))
                    .text_size(px(client.small_font(1.)))
                    .text_color(rgb(p.muted))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_uppercase()),
            )
            .child(
                split_row(
                    field("forward.localAddress", &self.local_address, locked, 8.),
                    field("forward.localPort", &self.local_port, locked, 8.),
                )
                .border_b_1()
                .border_color(rgba(p.border)),
            )
            .child(
                field("forward.remoteHost", &self.remote_host, true, 10.)
                    .py(px(8.))
                    .border_b_1()
                    .border_color(rgba(p.border)),
            )
            .child(split_row(
                field("forward.internalAddress", &self.remote_address, locked, 8.),
                field("forward.internalPort", &self.remote_port, locked, 8.),
            ));

        let action = match self.phase {
            Phase::Starting(_) => "forward.starting",
            Phase::Stopping(_) => "forward.stopping",
            Phase::Active(_) => "forward.stop",
            _ => "forward.start",
        };
        let caption = row()
            .gap(px(10.))
            .when(pending, |row| {
                row.child(
                    Spinner::new()
                        .icon(icon("loader-circle", 20.))
                        .with_size(px(20.))
                        .color(rgb(0xffffff).into()),
                )
            })
            .when(!pending, |row| {
                row.child(icon(if active { "power" } else { "play" }, 20.))
            })
            .child(client.t(action));
        let button = if active {
            Client::button_with_colors(
                "forward-toggle",
                caption,
                rgb(0xdc2626),
                rgb(0xffffff),
                rgb(0xb91c1c).into(),
            )
        } else {
            client.button("forward-toggle", caption, true)
        }
        .w_full()
        .h_auto()
        .p(px(14.))
        .text_size(px(client.font() * 1.1))
        .when(active, |button| button.font_weight(FontWeight::NORMAL))
        .when(pending, |button| {
            button
                .opacity(if active { 0.75 } else { 0.6 })
                .cursor_not_allowed()
        })
        .when(!pending, |button| {
            button.on_click(cx.listener(move |this, _, w, cx| this.toggle_forward(tab, w, cx)))
        });

        let heading = row()
            .gap(px(15.))
            .mb(px(20.))
            .child(
                center()
                    .size(px(50.))
                    .rounded(px(12.))
                    .bg(rgb(p.accent))
                    .text_color(rgb(0xffffff))
                    .shadow_md()
                    .child(icon("share-2", 28.)),
            )
            .child(
                column()
                    .child(
                        div()
                            .text_size(px(client.font() * 1.5))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    .child(div().opacity(0.7).child(self.server_name().to_owned())),
            );
        column().flex_1().min_w_0().min_h_0().child(
            column()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scrollbar()
                .id(("forward-view", tab))
                .child(
                    column()
                        .max_w(px(600.))
                        .w_full()
                        .mx_auto()
                        .p(px(40.))
                        .child(heading)
                        .child(
                            column()
                                .gap(px(15.))
                                .child(fields)
                                .when_some(self.error.as_ref(), |form, error| {
                                    form.child(
                                        div()
                                            .p(px(10.))
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(rgba(0xef444459))
                                            .bg(rgba(0xff00001a))
                                            .text_color(rgb(0xef4444))
                                            .text_size(px(client.small_font(1.)))
                                            .child(format!(
                                                "{}: {}",
                                                client.t("forward.error"),
                                                client.t(error)
                                            )),
                                    )
                                })
                                .child(
                                    column()
                                        .mt(px(10.))
                                        .gap(px(15.))
                                        .child(button)
                                        .children(self.browser_link(client)),
                                ),
                        ),
                ),
        )
    }

    fn browser_link(&self, client: &Client) -> Option<Stateful<Div>> {
        let url = match &self.phase {
            Phase::Active(active) => active.url.as_ref(),
            Phase::Stopping(url) => url.as_ref(),
            _ => None,
        }?
        .to_string();
        let p = client.ui.palette();
        let size = px((client.font() * 0.92).max(10.));
        Some(
            row()
                .id("forward-open-url")
                .w_full()
                .px(px(14.))
                .py(px(12.))
                .gap(px(12.))
                .border_1()
                .border_color(rgba(p.border))
                .rounded(px(10.))
                .bg(rgb(p.surface))
                .cursor_pointer()
                .child(
                    center()
                        .size(px(17.))
                        .rounded_full()
                        .bg(rgba(0x22c55e24))
                        .child(div().size(px(9.)).rounded_full().bg(rgb(0x22c55e))),
                )
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .text_size(size)
                        .child(
                            div()
                                .text_color(rgb(p.muted))
                                .child(client.t("forward.openInBrowser")),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .truncate()
                                .font_family(client.config.terminal_font_name.clone())
                                .text_color(rgb(p.accent))
                                .child(url.clone()),
                        ),
                )
                .child(icon("external-link", 18.).text_color(rgb(p.muted)))
                .on_click(move |_, _, cx| cx.open_url(&url)),
        )
    }

    fn fingerprint_view(
        &self,
        tab: usize,
        fingerprint: &Fingerprint,
        client: &Client,
        cx: &Context<Client>,
    ) -> Div {
        let p = client.ui.palette();
        let previous = fingerprint
            .previous
            .as_ref()
            .filter(|&value| value != &fingerprint.value);
        let secondary = px((client.font() * 0.9).max(10.));
        let fingerprint_value = |id: &'static str, value: &str| {
            div()
                .px(px(12.))
                .py(px(10.))
                .text_size(secondary)
                .bg(rgb(p.hover))
                .child(TextView::markdown(id, value.to_owned()).selectable(true))
        };
        let fingerprint_row = |key, value, border| {
            column()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(secondary)
                        .text_color(rgb(p.muted))
                        .child(client.t(key)),
                )
                .child(
                    fingerprint_value(key, value)
                        .rounded(px(10.))
                        .border_1()
                        .border_color(border),
                )
        };
        let os = self
            .server
            .os_pretty_name
            .as_deref()
            .filter(|os| !os.is_empty());
        let address = if self.server.user.is_empty() {
            format!("{}:{}", self.server.host, self.server.effective_port())
        } else {
            format!(
                "{}@{}:{}",
                self.server.user,
                self.server.host,
                self.server.effective_port()
            )
        };
        let server = row()
            .px(px(16.))
            .py(px(12.))
            .gap(px(12.))
            .bg(rgb(p.hover))
            .border_1()
            .border_color(rgba(p.border))
            .rounded(px(10.))
            .when_some(os, |row, os| row.child(os_icon(os, 34.)))
            .when(os.is_none(), |row| {
                row.child(icon("server", 34.).text_color(rgb(p.muted)))
            })
            .child(
                column()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.server_name().to_owned()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(secondary)
                            .text_color(rgb(p.muted))
                            .child(address),
                    ),
            );
        center()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .track_focus(&self.confirm_focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.answer_forward_fingerprint(tab, false, w, cx);
                }
            }))
            .child(
                column()
                    .id(("forward-fingerprint", tab))
                    .max_h(relative(0.96))
                    .overflow_y_scrollbar()
                    .w(px(520.))
                    .max_w(relative(0.9))
                    .px(px(24.))
                    .pt(px(20.))
                    .pb(px(24.))
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(client.font() * 1.2))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(client.t(if previous.is_some() {
                                "terminal.fingerprintChangedTitle"
                            } else {
                                "terminal.fingerprintTitle"
                            })),
                    )
                    .child(server)
                    .when_some(previous, |panel, previous| {
                        panel
                            .child(
                                div()
                                    .px(px(12.))
                                    .py(px(10.))
                                    .rounded(px(10.))
                                    .bg(rgb(0xdc2626))
                                    .text_color(rgb(0xffffff))
                                    .text_size(secondary)
                                    .child(client.t("terminal.fingerprintChangedWarning")),
                            )
                            .child(
                                div()
                                    .text_size(secondary)
                                    .text_color(rgb(p.muted))
                                    .child(client.t("terminal.fingerprintChangedDesc")),
                            )
                            .child(fingerprint_row(
                                "terminal.fingerprintPrevious",
                                previous,
                                rgba(p.border),
                            ))
                            .child(fingerprint_row(
                                "terminal.fingerprintNew",
                                &fingerprint.value,
                                rgb(p.accent),
                            ))
                    })
                    .when(previous.is_none() && self.server.id.is_none(), |panel| {
                        panel.child(
                            div()
                                .px(px(12.))
                                .py(px(10.))
                                .rounded(px(10.))
                                .bg(rgb(p.hover))
                                .border_1()
                                .border_color(rgba(p.border))
                                .text_color(rgb(p.muted))
                                .text_size(secondary)
                                .child(client.t("terminal.fingerprintNotSaved")),
                        )
                    })
                    .when(previous.is_none(), |panel| {
                        panel.child(
                            column()
                                .bg(rgb(p.hover))
                                .rounded(px(10.))
                                .overflow_hidden()
                                .child(
                                    row()
                                        .px(px(12.))
                                        .py(px(10.))
                                        .gap(px(8.))
                                        .border_b_1()
                                        .border_color(rgba(p.border))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(icon("shield-check", 16.).text_color(rgb(p.accent)))
                                        .child(client.t("terminal.fingerprintValue")),
                                )
                                .child(fingerprint_value(
                                    "forward-fingerprint-value",
                                    &fingerprint.value,
                                )),
                        )
                    })
                    .child(
                        row()
                            .gap(px(10.))
                            .child(
                                client
                                    .button(
                                        "forward-reject",
                                        client.t("terminal.fingerprintReject"),
                                        false,
                                    )
                                    .flex_1()
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.answer_forward_fingerprint(tab, false, w, cx)
                                    })),
                            )
                            .child(
                                client
                                    .button(
                                        "forward-accept",
                                        client.t("terminal.fingerprintAccept"),
                                        true,
                                    )
                                    .flex_1()
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.answer_forward_fingerprint(tab, true, w, cx)
                                    })),
                            ),
                    ),
            )
    }
}
