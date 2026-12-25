use super::*;
use super::file_actions::FileDialog;
use gpui_component::text::TextView;

impl Client {
    pub(super) fn retry_sftp(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.remotes.get_mut(&tab) else {
            return;
        };
        if remote.pending.is_some() {
            return;
        }
        remote.sftp_reconnect = None;
        if let Phase::Ready(connection) = &remote.phase {
            if !connection.is_closed() {
                let path = remote
                    .profile(cx)
                    .sftp_default_directory
                    .unwrap_or_default();
                self.browse(tab, path, window, cx);
                return;
            }
            remote.phase = Phase::Form;
            remote.browser.editors.clear();
            remote.browser.dialog = None;
            remote.dir = Directory::default();
        }
        if matches!(remote.phase, Phase::Form)
            && let Some(saved) = &remote.saved
            && let Some(server) = self
                .config
                .favorites
                .iter()
                .find(|item| {
                    if saved.id.is_some() {
                        item.id == saved.id
                    } else {
                        catalog::same_server(item, saved)
                    }
                })
                .filter(|server| *server != saved)
        {
            if !catalog::same_server(saved, server) || saved.auth_type != server.auth_type {
                remote
                    .secret
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            for (field, value) in [
                (&remote.host, server.host.clone()),
                (&remote.port, server.effective_port().to_string()),
                (&remote.user, server.user.clone()),
            ] {
                field.update(cx, |field, cx| field.set_value(value, window, cx));
            }
            remote.saved = Some(server.clone());
        }
        self.connect(tab, window, cx);
    }

    pub(super) fn watch_sftp_connection(
        &mut self,
        tab: usize,
        connection: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let watching = this.update_in(cx, |this, window, cx| {
                    let Some(remote) = this.remotes.get_mut(&tab) else {
                        return false;
                    };
                    let Phase::Ready(current) = &remote.phase else {
                        return false;
                    };
                    if !Arc::ptr_eq(&current.handle, &connection.handle) {
                        return false;
                    }
                    if !connection.is_closed() {
                        this.collect_editor_changes(tab, window, cx);
                        return true;
                    }
                    if !remote.files {
                        return false;
                    }
                    if let Some(request) = remote.pending.take() {
                        request.abort();
                    }
                    remote.phase = Phase::Form;
                    remote.dir = Directory::default();
                    remote.browser.dialog = None;
                    remote.browser.editors.clear();
                    remote.browser.dismiss_menu();
                    remote.browser.set_directory_loading(false, cx);
                    remote.browser.finish_transfer(true);
                    remote.error = Some("sftp.connectionClosed".into());
                    this.schedule_sftp_reconnect(tab, window, cx);
                    cx.notify();
                    false
                });
                if !matches!(watching, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn schedule_sftp_reconnect(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let deadline = cx.background_executor().now() + Duration::from_secs(5);
        self.remotes.get_mut(&tab).unwrap().sftp_reconnect = Some(deadline);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let waiting = this.update_in(cx, |this, window, cx| {
                    if this
                        .remotes
                        .get(&tab)
                        .and_then(|remote| remote.sftp_reconnect)
                        != Some(deadline)
                    {
                        return false;
                    }
                    if cx.background_executor().now() >= deadline {
                        this.connect(tab, window, cx);
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

pub(super) fn server_address(server: &SshConfig) -> String {
    let port = server.effective_port();
    if server.host.contains(':') && !server.host.starts_with('[') {
        format!("[{}]:{port}", server.host)
    } else {
        format!("{}:{port}", server.host)
    }
}

fn server_details(c: &Client, server: &SshConfig, compact: bool) -> Div {
    let p = c.ui.palette();
    let size = if compact { 34. } else { 48. };
    let name = if server.name.trim().is_empty() {
        server.host.clone()
    } else {
        server.name.clone()
    };
    let address = server_address(server);
    row()
        .gap(px(if compact { 12. } else { 16. }))
        .child(os_icon(
            server.os_pretty_name.as_deref().unwrap_or_default(),
            size,
        ))
        .child(
            column()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(if compact { c.font() } else { c.font() + 8. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(if compact { c.font() - 1. } else { c.font() }))
                        .text_color(rgb(p.muted))
                        .child(if compact && !server.user.is_empty() {
                            format!("{}@{address}", server.user)
                        } else {
                            format!("SFTP {address}")
                        }),
                ),
        )
}

pub(crate) fn connection_spinner(
    id: &'static str,
    size: f32,
    color: u32,
    period_ms: u64,
) -> impl IntoElement {
    icon("loader-circle", size)
        .text_color(rgb(color))
        .with_animation(
            id,
            Animation::new(Duration::from_millis(period_ms)).repeat(),
            |icon, phase| icon.transform(Transformation::rotate(percentage(phase))),
        )
}

#[derive(IntoElement)]
struct ConnectionRing {
    color: u32,
    turn: f32,
}

impl RenderOnce for ConnectionRing {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        use std::f32::consts::{FRAC_PI_4, TAU};

        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let radius = px(26.);
                let center = bounds.center();
                let angle = self.turn * TAU;
                let end = |angle: f32| center + point(radius * angle.cos(), radius * angle.sin());
                let mut arc = PathBuilder::stroke(px(4.));
                arc.move_to(end(angle - FRAC_PI_4));
                arc.arc_to(
                    point(radius, radius),
                    px(0.),
                    true,
                    false,
                    end(angle + FRAC_PI_4),
                );
                if let Ok(path) = arc.build() {
                    window.paint_path(path, rgb(self.color));
                }
            },
        )
        .absolute()
        .size(px(56.))
        .left(px(-6.))
        .top(px(-6.))
    }
}

impl Remote {
    pub(crate) fn focus_sftp_content(&self, window: &mut Window, cx: &mut App) {
        if !self.files {
            return;
        }
        match self.phase {
            Phase::Fingerprint(_) => self.fingerprint_focus.focus(window, cx),
            Phase::Challenge(_, _) => self.secret.update(cx, |input, cx| input.focus(window, cx)),
            Phase::Ready(_) if !self.dir.path.is_empty() => match &self.browser.dialog {
                Some(
                    FileDialog::Overwrite(OverwritePrompt { focus, .. })
                    | FileDialog::Updates { focus, .. }
                    | FileDialog::Application { focus, .. },
                ) => {
                    focus.focus(window, cx);
                }
                None => self.browser.focus_list(window, cx),
                _ => {}
            },
            _ => {}
        }
    }

    pub(super) fn sftp_connection_panel(&self, c: &Client, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let server = self.profile(cx);
        let content = if self.pending.is_some() {
            self.connection_progress(c, matches!(self.phase, Phase::Ready(_)), cx)
        } else {
            self.sftp_connection_form(c, &server, cx)
        };
        column()
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .min_h_0()
            .min_w_0()
            .child(
                column()
                    .id(("sftp-connection", tab))
                    .w(px(560.))
                    .max_w(relative(0.95))
                    .h_full()
                    .overflow_y_scrollbar()
                    .justify_center()
                    .px(px(48.))
                    .py(px(36.))
                    .gap(px(40.))
                    .child(server_details(c, &server, false))
                    .child(content),
            )
    }
}

pub(crate) fn connection_diagram(
    c: &Client,
    destination: &str,
    spinning: bool,
    opening: bool,
) -> Div {
    let p = c.ui.palette();
    let node = |glyph, spinning, ready| {
        center()
            .relative()
            .size(px(44.))
            .when(spinning, |d| {
                d.child(
                    ConnectionRing {
                        color: p.accent,
                        turn: 0.,
                    }
                    .with_animation(
                        "sftp-connection-ring",
                        Animation::new(Duration::from_millis(1500)).repeat(),
                        |mut ring, turn| {
                            ring.turn = turn;
                            ring
                        },
                    ),
                )
            })
            .child(
                center()
                    .size_full()
                    .rounded_full()
                    .bg(rgb(if ready { p.accent } else { p.hover }))
                    .text_color(rgb(if ready { 0xffffff } else { p.muted }))
                    .when(!ready, |d| d.border_1().border_color(rgba(p.border)))
                    .child(icon(glyph, 22.)),
            )
    };
    row()
        .relative()
        .h(px(60.))
        .px(px(20.))
        .justify_between()
        .child(
            div()
                .absolute()
                .left(px(42.))
                .right(px(42.))
                .top(px(29.))
                .h(px(2.))
                .bg(if opening {
                    rgb(p.accent)
                } else {
                    rgba(p.border)
                }),
        )
        .child(node("plug", spinning, true))
        .child(node(destination, false, opening))
}

impl Remote {
    pub(super) fn connection_progress(&self, c: &Client, opening: bool, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let tab = self.tab;
        column()
            .gap(px(if self.files { 44. } else { 50. }))
            .child(connection_diagram(
                c,
                if self.files { "folder" } else { "terminal" },
                self.files || !opening,
                opening,
            ))
            .child(
                center()
                    .gap(px(12.))
                    .text_color(rgb(p.accent))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(c.font() + 2.))
                    .child(connection_spinner(
                        "sftp-connection-status",
                        20.,
                        p.accent,
                        1000,
                    ))
                    .child(c.t(if opening && self.files {
                        "sftp.openingDirectory"
                    } else if opening {
                        "terminal.connected"
                    } else {
                        "terminal.connecting"
                    })),
            )
            .child(
                row().child(
                    c.button("sftp-connection-close", c.t("common.close"), false)
                        .h(px(46.))
                        .px(px(32.))
                        .when(!self.files, |button| button.h_auto().py(px(12.)))
                        .on_click(cx.listener(move |this, _, _, cx| this.close_remote(tab, cx))),
                ),
            )
    }

    fn sftp_connection_form(&self, c: &Client, server: &SshConfig, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let tab = self.tab;
        let authentication_error = self.error.as_deref() == Some("terminal.authFailed");
        let missing_user = server.user_name().is_empty();
        let passphrase_error = self.error.as_deref() == Some("errors.keyPassphraseRequired");
        let challenge = match &self.phase {
            Phase::Challenge(_, prompt) => Some(prompt),
            _ => None,
        };
        let closed = self.error.as_deref() == Some("sftp.connectionClosed");
        let countdown = self.sftp_reconnect.map(|deadline| {
            deadline
                .saturating_duration_since(cx.background_executor().now())
                .as_secs_f64()
                .ceil() as u64
        });
        let mut content = column().gap(px(18.)).items_center();
        if let Some(error) = &self.error {
            let tone = if closed { p.muted } else { 0xef4444 };
            let glyph = if closed {
                "plug"
            } else if authentication_error || passphrase_error {
                "lock"
            } else {
                "triangle-alert"
            };
            content = content
                .child(
                    center()
                        .size(px(48.))
                        .rounded(px(12.))
                        .bg(rgba((tone << 8) | 26))
                        .child(icon(glyph, 24.).text_color(rgb(tone))),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(c.font() + 2.))
                        .child(c.t(error)),
                );
        }
        if let Some(countdown) = countdown.filter(|&seconds| seconds > 0) {
            content = content.child(
                div().text_color(rgb(p.muted)).child(
                    c.t("terminal.reconnectIn")
                        .replace("{n}", &countdown.to_string()),
                ),
            );
        }
        if missing_user && challenge.is_none() {
            content = content.child(
                column()
                    .w_full()
                    .gap(px(6.))
                    .child(c.t("connection.user"))
                    .child(c.text_input(&self.user, 8.)),
            );
        }
        if challenge.is_some() || authentication_error || passphrase_error || missing_user {
            let label = match challenge {
                Some(SecretPrompt::Passphrase) => c.t("terminal.authPassphrase"),
                Some(SecretPrompt::Password { prompts, .. }) => prompts
                    .first()
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| c.t("terminal.authPassword")),
                None if server.auth_type_is_key() => c.t("terminal.authPassphrase"),
                None => c.t("terminal.authPassword"),
            };
            content = content.child(
                column()
                    .w_full()
                    .gap(px(6.))
                    .when_some(challenge, |d, prompt| {
                        if let SecretPrompt::Password {
                            name, instructions, ..
                        } = prompt
                        {
                            d.when(!name.trim().is_empty(), |d| d.child(name.clone()))
                                .when(!instructions.trim().is_empty(), |d| {
                                    d.child(instructions.clone())
                                })
                        } else {
                            d
                        }
                    })
                    .child(label)
                    .child(c.text_input(&self.secret, 8.)),
            );
        }
        let edited = server.clone();
        content.child(
            row()
                .justify_center()
                .flex_wrap()
                .gap(px(12.))
                .child(
                    c.button("sftp-connection-close", c.t("common.close"), false)
                        .h(px(44.))
                        .px(px(22.))
                        .on_click(cx.listener(move |this, _, _, cx| this.close_remote(tab, cx))),
                )
                .when(challenge.is_none(), |d| {
                    d.child(
                        c.button("sftp-edit-connection", c.t("common.edit"), false)
                            .h(px(44.))
                            .px(px(22.))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.remotes.get_mut(&tab).unwrap().sftp_reconnect = None;
                                this.edit_connection(edited.clone(), w, cx);
                            })),
                    )
                })
                .child(
                    c.button(
                        "sftp-connect",
                        c.t(if closed {
                            "terminal.reconnect"
                        } else {
                            "common.connect"
                        }),
                        true,
                    )
                    .h(px(44.))
                    .px(px(22.))
                    .on_click(cx.listener(move |this, _, w, cx| this.retry_sftp(tab, w, cx))),
                ),
        )
    }

    pub(super) fn host_fingerprint(&self, c: &Client, value: &str, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let tab = self.tab;
        let server = self.profile(cx);
        let previous = server.fingerprint.as_deref().filter(|old| *old != value);
        let fingerprint = |id, value: &str| {
            div()
                .px(px(12.))
                .py(px(10.))
                .min_w_0()
                .text_size(px(c.font() - 1.))
                .child(TextView::markdown(id, value.to_owned()).selectable(true))
        };
        let fingerprint_row = |key, value, border| {
            column()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(c.font() - 1.))
                        .text_color(rgb(p.muted))
                        .child(c.t(key)),
                )
                .child(
                    fingerprint(key, value)
                        .bg(rgb(p.hover))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(border),
                )
        };
        center()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .track_focus(&self.fingerprint_focus)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_remote(tab, cx);
                }
            }))
            .child(
                column()
                    .id(("sftp-fingerprint", tab))
                    .w(px(520.))
                    .max_w(relative(0.90))
                    .max_h(relative(0.96))
                    .overflow_y_scroll()
                    .px(px(24.))
                    .pt(px(20.))
                    .pb(px(24.))
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(c.font() * 1.2))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(c.t(if previous.is_some() {
                                "terminal.fingerprintChangedTitle"
                            } else {
                                "terminal.fingerprintTitle"
                            })),
                    )
                    .child(
                        server_details(c, &server, true)
                            .px(px(16.))
                            .py(px(12.))
                            .bg(rgb(p.hover))
                            .border_1()
                            .border_color(rgba(p.border))
                            .rounded(px(10.)),
                    )
                    .when_some(previous, |d, old| {
                        d.child(
                            div()
                                .px(px(12.))
                                .py(px(10.))
                                .rounded(px(10.))
                                .bg(rgb(0xef4444))
                                .text_color(rgb(0xffffff))
                                .text_size(px(c.font() - 1.))
                                .child(c.t("terminal.fingerprintChangedWarning")),
                        )
                        .child(
                            div()
                                .text_color(rgb(p.muted))
                                .text_size(px(c.font() - 1.))
                                .child(c.t("terminal.fingerprintChangedDesc")),
                        )
                        .child(fingerprint_row(
                            "terminal.fingerprintPrevious",
                            old,
                            rgba(p.border),
                        ))
                        .child(fingerprint_row(
                            "terminal.fingerprintNew",
                            value,
                            rgb(p.accent),
                        ))
                    })
                    .when(previous.is_none(), |d| {
                        d.when(self.saved.is_none() && !self.draft.favorite, |d| {
                            d.child(
                                div()
                                    .px(px(12.))
                                    .py(px(10.))
                                    .rounded(px(10.))
                                    .bg(rgb(p.hover))
                                    .text_color(rgb(p.muted))
                                    .child(c.t("terminal.fingerprintNotSaved")),
                            )
                        })
                        .child(
                            column()
                                .bg(rgb(p.hover))
                                .rounded(px(10.))
                                .overflow_hidden()
                                .child(
                                    row()
                                        .px(px(12.))
                                        .py(px(10.))
                                        .gap(px(8.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .border_b_1()
                                        .border_color(rgba(p.border))
                                        .child(icon("shield-check", 16.).text_color(rgb(p.accent)))
                                        .child(c.t("terminal.fingerprintValue")),
                                )
                                .child(fingerprint("sftp-host-key-value", value)),
                        )
                    })
                    .child(
                        row()
                            .gap(px(10.))
                            .child(
                                c.button(
                                    "sftp-fingerprint-reject",
                                    c.t("terminal.fingerprintReject"),
                                    false,
                                )
                                .flex_1()
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.close_remote(tab, cx)),
                                ),
                            )
                            .child(
                                c.button(
                                    "sftp-fingerprint-accept",
                                    c.t("terminal.fingerprintAccept"),
                                    true,
                                )
                                .flex_1()
                                .on_click(cx.listener(
                                    move |this, _, w, cx| this.accept_fingerprint(tab, w, cx),
                                )),
                            ),
                    ),
            )
    }
}
