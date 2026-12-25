use super::*;
use crate::ui::{Palette, TerminalPalette};

impl Client {
    pub(crate) fn ssh_theme<'a>(&'a self, window: &Window) -> &'a str {
        match self.config.terminal_theme.as_str() {
            "" | "Interface" => &self.ui.palette().name,
            "Auto" => match window.appearance() {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => "Dark",
                _ => "Light",
            },
            theme => theme,
        }
    }

    pub(super) fn ssh_palette(&self, window: &Window) -> TerminalPalette {
        self.ui.terminal_palette(self.ssh_theme(window))
    }

    pub(crate) fn ssh_ui_palette(&self, window: &Window) -> &Palette {
        let theme = self.ssh_theme(window);
        self.ui
            .themes
            .iter()
            .find(|palette| palette.name == theme)
            .unwrap_or_else(|| self.ui.palette())
    }

    pub(super) fn prepare_ssh_terminal(
        &mut self,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remotes[&tab].terminal.is_some() {
            return;
        }
        let client = cx.entity().downgrade();
        let history = self.config.terminal_scrollback;
        let terminal =
            cx.new(|cx| terminal::Terminal::new(client, tab, terminal::Source::Ssh, history, cx));
        cx.subscribe_in(
            &terminal,
            window,
            move |this, terminal, event, window, cx| {
                let Some(remote) = this.remotes.get_mut(&tab) else {
                    return;
                };
                if remote.terminal.as_ref() != Some(&terminal) {
                    return;
                }
                match event {
                    terminal::Status::Fitted => {
                        if std::mem::take(&mut remote.ssh_connect_requested) {
                            this.connect(tab, window, cx);
                        }
                    }
                    terminal::Status::Ready => {
                        if this.page == Page::Remote(tab) {
                            this.focus_remote_tab(tab, window, cx);
                        }
                        cx.notify();
                    }
                    terminal::Status::Ended { failed } => {
                        this.ssh_shell_ended(tab, *failed, window, cx);
                    }
                    terminal::Status::LocalExited(_) | terminal::Status::LocalError(_) => {}
                }
            },
        )
        .detach();
        self.remotes.get_mut(&tab).unwrap().terminal = Some(terminal);
    }

    pub(super) fn start_remote_shell(
        &mut self,
        tab: usize,
        initial_commands: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = &self.remotes[&tab];
        if let (Phase::Ready(connection), Some(terminal)) = (&remote.phase, &remote.terminal) {
            terminal.update(cx, |terminal, cx| {
                terminal.start(
                    &self.runtime,
                    connection.clone(),
                    initial_commands,
                    window,
                    cx,
                );
            });
        }
    }

    fn ssh_shell_ended(
        &mut self,
        tab: usize,
        failed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remotes.get_mut(&tab).unwrap();
        if let Phase::Ready(connection) = std::mem::replace(&mut remote.phase, Phase::Form) {
            self.runtime
                .spawn(async move { connection.disconnect("SSH shell ended").await });
        }
        remote.error = Some(
            if failed {
                "errors.shellError"
            } else {
                "terminal.closed"
            }
            .into(),
        );
        if !failed {
            let deadline = cx.background_executor().now() + Duration::from_secs(5);
            remote.ssh_reconnect = Some(deadline);
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let waiting = this.update_in(cx, |this, window, cx| {
                        let Some(remote) = this.remotes.get_mut(&tab) else {
                            return false;
                        };
                        if remote.ssh_reconnect != Some(deadline) {
                            return false;
                        }
                        if cx.background_executor().now() >= deadline {
                            this.restart_ssh(tab, window, cx);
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
        cx.notify();
    }

    fn restart_ssh(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let remote = self.remotes.get_mut(&tab).unwrap();
        if let Some(terminal) = &remote.terminal {
            terminal.update(cx, terminal::Terminal::reset);
        }
        remote.ssh_reconnect = None;
        self.connect(tab, window, cx);
    }

    pub(crate) fn focus_remote_tab(&self, tab: usize, window: &mut Window, cx: &mut App) {
        if let Some(state) = self.s3_tabs.get(&tab) {
            if let Some(prompt) = &state.overwrite {
                prompt.focus.focus(window, cx);
            }
            return;
        }
        if let Some(local) = self.local_tabs.get(&tab) {
            local.focus(window, cx);
            return;
        }
        if let Some(forward) = self.forwards.get(&tab) {
            forward.focus_confirmation(window, cx);
        }
        let Some(remote) = self.remotes.get(&tab) else {
            return;
        };
        if remote.files {
            remote.focus_sftp_content(window, cx);
            return;
        }
        match &remote.phase {
            Phase::Ready(_) => {
                if let Some(terminal) = &remote.terminal {
                    terminal.read(cx).focus_handle().focus(window, cx);
                }
            }
            Phase::Fingerprint(_) => remote.fingerprint_focus.focus(window, cx),
            Phase::Challenge(..) => remote
                .secret
                .update(cx, |input, cx| input.focus(window, cx)),
            Phase::Form if remote.needs_ssh_login() => {
                remote.user.update(cx, |input, cx| input.focus(window, cx));
            }
            _ => {}
        }
    }

    fn tab_ids(&self) -> impl Iterator<Item = usize> + Clone + '_ {
        self.remotes
            .keys()
            .chain(self.s3_tabs.keys())
            .chain(self.forwards.keys())
            .chain(self.mcp_tabs.keys())
            .chain(self.local_tabs.keys())
            .copied()
    }

    pub(super) fn adjacent_remote_tab(&self, closed: usize) -> Page {
        self.tab_ids()
            .filter(|&id| id < closed)
            .max()
            .or_else(|| self.tab_ids().min())
            .map_or(Page::Home, Page::Remote)
    }

    pub(super) fn cycle_terminal_tabs(
        &mut self,
        previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Page::Remote(tab) = self.page else { return };
        let target = if previous {
            self.tab_ids()
                .filter(|&id| id < tab)
                .max()
                .or_else(|| self.tab_ids().max())
        } else {
            self.tab_ids()
                .filter(|&id| id > tab)
                .min()
                .or_else(|| self.tab_ids().min())
        };
        if let Some(tab) = target {
            self.page = Page::Remote(tab);
            self.focus_remote_tab(tab, window, cx);
            cx.notify();
        }
    }
}

impl Remote {
    pub(super) fn needs_ssh_login(&self) -> bool {
        !self.files
            && ((self.terminal.is_none()
                && self
                    .saved
                    .as_ref()
                    .is_some_and(|server| server.user_name().is_empty()))
                || self.error.as_deref() == Some("terminal.loginRequired"))
    }

    pub(crate) fn is_ssh_tab(&self) -> bool {
        !self.files && (self.terminal.is_some() || self.saved.is_some())
    }

    pub(super) fn ssh_view(&self, c: &Client, window: &Window, cx: &Context<Client>) -> Div {
        let theme = c.ssh_palette(window);
        let mut layout = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground));
        if let Some(terminal) = &self.terminal {
            layout = layout.child(terminal.clone());
            if terminal.read(cx).is_ready() {
                return if let Some(monitor) = c
                    .ssh_monitor
                    .as_ref()
                    .filter(|monitor| monitor.tab == self.tab)
                {
                    column()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .child(layout)
                        .child(monitor.view.clone())
                } else {
                    layout
                };
            }
        }
        let server = self.profile(cx);
        if let Phase::Fingerprint(value) = &self.phase {
            return layout.child(
                self.host_fingerprint(c, value, cx)
                    .absolute()
                    .inset_0()
                    .size_full(),
            );
        }
        let waiting = self.pending.is_some()
            || self.ssh_connect_requested
            || matches!(self.phase, Phase::Ready(_));
        let login = self.needs_ssh_login();
        let passphrase = matches!(self.phase, Phase::Challenge(_, SecretPrompt::Passphrase))
            || self.error.as_deref() == Some("errors.keyPassphraseRequired");
        let password = matches!(
            self.phase,
            Phase::Challenge(_, SecretPrompt::Password { .. })
        ) || self.error.as_deref() == Some("terminal.authFailed");
        let content = if !waiting && (login || passphrase || password) {
            self.ssh_credentials(c, login, passphrase, cx)
        } else {
            let address = sftp_connection::server_address(&server);
            let name = if server.name.is_empty() {
                server.host.clone()
            } else {
                server.name.clone()
            };
            column()
                .w(px(550.))
                .max_w(relative(0.95))
                .p(px(48.))
                .gap(px(40.))
                .child(
                    row()
                        .gap(px(16.))
                        .child(os_icon(
                            server.os_pretty_name.as_deref().unwrap_or_default(),
                            48.,
                        ))
                        .child(
                            column()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(c.font() + 10.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(c.font() + 2.))
                                        .text_color(rgb(c.ui.palette().muted))
                                        .child(format!("SSH {address}")),
                                ),
                        ),
                )
                .child(if waiting {
                    self.connection_progress(c, matches!(self.phase, Phase::Ready(_)), cx)
                } else {
                    self.ssh_connection_error(c, server, cx)
                })
        };
        layout.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .child(content),
        )
    }

    fn ssh_connection_error(&self, c: &Client, server: SshConfig, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let closed = self.error.as_deref() == Some("terminal.closed");
        let countdown = self.ssh_reconnect.map(|time| {
            let remaining = time.saturating_duration_since(cx.background_executor().now());
            let seconds = (remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0)).max(1);
            c.t("terminal.reconnectIn")
                .replace("{n}", &seconds.to_string())
        });
        let color = if closed {
            c.ui.palette().muted
        } else {
            0xef4444
        };
        let status = self
            .error
            .as_ref()
            .map_or_else(|| c.t("common.error"), |error| c.t(error));
        column()
            .items_center()
            .gap(px(24.))
            .child(
                center()
                    .size(px(48.))
                    .rounded(px(12.))
                    .bg(rgba((color << 8) | 25))
                    .text_color(rgb(color))
                    .child(icon(if closed { "plug" } else { "triangle-alert" }, 24.)),
            )
            .child(
                column()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(c.font() + 4.))
                            .font_weight(FontWeight::BOLD)
                            .child(status),
                    )
                    .children(countdown.map(|caption| div().opacity(0.7).child(caption))),
            )
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        c.button("ssh-close", c.t("common.close"), false)
                            .h_auto()
                            .px(px(28.))
                            .py(px(12.))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.close_remote(tab, cx)),
                            ),
                    )
                    .child(
                        c.button("ssh-edit", c.t("common.edit"), false)
                            .h_auto()
                            .px(px(28.))
                            .py(px(12.))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_connection(server.clone(), window, cx)
                            })),
                    )
                    .child(
                        c.button(
                            "ssh-retry",
                            c.t(if closed {
                                "terminal.reconnect"
                            } else {
                                "common.connect"
                            }),
                            true,
                        )
                        .h_auto()
                        .px(px(28.))
                        .py(px(12.))
                        .on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.restart_ssh(tab, window, cx)
                            }),
                        ),
                    ),
            )
    }

    fn ssh_credentials(
        &self,
        c: &Client,
        login: bool,
        passphrase: bool,
        cx: &Context<Client>,
    ) -> Div {
        let tab = self.tab;
        let label = if passphrase {
            "terminal.authPassphrase"
        } else {
            "terminal.authPassword"
        };
        let title = if login {
            "terminal.loginRequired"
        } else {
            "terminal.authTitle"
        };
        let prompt = match &self.phase {
            Phase::Challenge(_, SecretPrompt::Password { prompts, .. }) => prompts.first().cloned(),
            _ => None,
        };
        c.surface()
            .w(px(460.))
            .max_w(relative(0.95))
            .p(px(24.))
            .rounded(px(12.))
            .child(
                column()
                    .gap(px(14.))
                    .child(
                        div()
                            .text_size(px(c.font() + 4.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(c.t(title)),
                    )
                    .when(login, |d| {
                        d.child(
                            column()
                                .gap(px(6.))
                                .child(c.t("connection.user"))
                                .child(c.text_input(&self.user, 8.)),
                        )
                    })
                    .when(!login || !self.profile(cx).auth_type_is_key(), |d| {
                        d.child(
                            column()
                                .gap(px(6.))
                                .child(prompt.unwrap_or_else(|| c.t(label)))
                                .child(c.text_input(&self.secret, 8.)),
                        )
                    })
                    .children(
                        self.error
                            .as_ref()
                            .map(|error| div().text_color(rgb(0xef4444)).child(c.t(error))),
                    )
                    .child(
                        row()
                            .justify_end()
                            .gap(px(12.))
                            .child(
                                c.button("ssh-cancel-auth", c.t("common.cancel"), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.close_remote(tab, cx)
                                    })),
                            )
                            .child(
                                c.button("ssh-continue-auth", c.t("terminal.loginContinue"), true)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.connect(tab, window, cx)
                                    })),
                            ),
                    ),
            )
    }
}
