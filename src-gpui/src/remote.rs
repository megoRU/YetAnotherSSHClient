use super::*;
mod browser;
mod connection;
use std::time::Duration;
use yassh_gpui::{
    config::SshConfig,
    secrets,
    sftp::{files, subsystem, utils},
    ssh::{
        auth::SessionAuth,
        session::{self, ConnectOutcome, Connection, SecretPrompt, SshError},
    },
};

enum Phase {
    Form,
    Fingerprint(String),
    Challenge(Connection, SecretPrompt),
    Ready(Connection),
}

#[derive(Default)]
struct Directory {
    path: String,
    entries: Vec<files::FileEntry>,
}

pub struct Remote {
    tab: usize,
    pending: Option<tokio::task::AbortHandle>,
    saved: Option<SshConfig>,
    draft: connection::Draft,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    secret: Entity<InputState>,
    command: Entity<InputState>,
    phase: Phase,
    error: Option<String>,
    files: bool,
    dir: Directory,
    browser: browser::Browser,
    output: String,
}

impl Remote {
    pub fn connected_server_id(&self) -> Option<String> {
        if matches!(self.phase, Phase::Ready(_)) {
            self.saved.as_ref().and_then(|server| server.id.clone())
        } else {
            None
        }
    }
}

impl Client {
    pub fn close_remote(&mut self, tab: usize, cx: &mut Context<Self>) {
        let Some(remote) = self.remotes.remove(&tab) else {
            return;
        };
        if let Some(task) = remote.pending {
            task.abort();
        }
        if let Phase::Ready(conn) | Phase::Challenge(conn, _) = remote.phase {
            self.runtime.spawn(async move {
                conn.disconnect("Tab closed").await;
            });
        }
        if self.page == Page::Remote(tab) {
            self.page = Page::Home;
        }
        cx.notify();
    }

    pub fn open_remote(
        &mut self,
        index: Option<usize>,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.next_tab;
        self.next_tab += 1;
        let saved = index.map(|i| self.config.favorites[i].clone());
        let server = saved.clone().unwrap_or_default();
        let auto_connect = index.is_some() && !server.user_name().is_empty();
        let command = input(String::new(), false, window, cx);
        cx.subscribe_in(&command, window, move |this, _, event, window, cx| {
            if this.page != Page::Remote(tab) {
                return;
            }
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.execute(tab, window, cx);
            }
        })
        .detach();
        let secret = input(String::new(), true, window, cx);
        cx.subscribe_in(&secret, window, move |this, _, event, window, cx| {
            if this.page != Page::Remote(tab) {
                return;
            }
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.connect(tab, window, cx);
            }
        })
        .detach();
        if index.is_none() {
            secret.update(cx, |s, cx| s.set_placeholder("••••••••", window, cx));
        }
        let draft = connection::Draft::new(self, window, cx);
        let host = input(server.host.clone(), false, window, cx);
        let port = input(server.effective_port().to_string(), false, window, cx);
        let user = input(
            if index.is_none() {
                "root".into()
            } else {
                server.user
            },
            false,
            window,
            cx,
        );
        host.update(cx, |s, cx| s.set_placeholder("127.0.0.1", window, cx));
        for state in [&host, &port, &user] {
            cx.subscribe(state, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
        }
        self.remotes.insert(
            tab,
            Remote {
                tab,
                pending: None,
                saved,
                files,
                phase: Phase::Form,
                dir: Directory::default(),
                browser: Default::default(),
                error: None,
                output: String::new(),
                draft,
                host,
                port,
                user,
                secret,
                command,
            },
        );
        self.page = Page::Remote(tab);
        cx.notify();
        if auto_connect {
            self.connect(tab, window, cx);
        }
    }

    // Не применяем результат после закрытия вкладки или начала другого запроса.
    fn request<T: Send + 'static>(
        &mut self,
        tab: usize,
        job: impl Future<Output = Result<T, String>> + Send + 'static,
        finish: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get_mut(&tab) else {
            return;
        };
        if remote.pending.is_some() {
            return;
        }
        remote.error = None;
        let task = self.runtime.spawn(job);
        let id = task.id();
        remote.pending = Some(task.abort_handle());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await.unwrap_or_else(|_| Err("common.error".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(remote) = this.remotes.get_mut(&tab) else {
                    return;
                };
                if remote.pending.as_ref().map(|t| t.id()) != Some(id) {
                    return;
                }
                remote.pending = None;
                match result {
                    Ok(value) => finish(this, value, window, cx),
                    Err(key) => remote.error = Some(key),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.remotes.get_mut(&tab) else {
            return;
        };
        if r.pending.is_some() {
            return;
        }
        if matches!(r.phase, Phase::Ready(_)) {
            return;
        }
        let mut server = r.profile(cx);
        let invalid = if server.host.is_empty() {
            Some("connection.hostRequired")
        } else if server.port == 0 {
            Some("forward.invalidPort")
        } else if server.user.is_empty() {
            Some("terminal.loginRequired")
        } else {
            None
        };
        if let Some(key) = invalid {
            r.error = Some(key.into());
            cx.notify();
            return;
        }
        if server.auth_type_is_key()
            && r.saved.is_none()
            && server.private_key_path.is_none()
            && server.private_key.is_none()
        {
            r.error = Some("connection.keyNotSet".into());
            cx.notify();
            return;
        }
        let secret = r.secret.read(cx).value().to_string();
        let mut auth = SessionAuth::default();
        if !secret.is_empty() {
            if server.auth_type_is_key() {
                auth.key_passphrase = Some(secret.clone());
            } else {
                auth.password = Some(secret.clone());
            }
        }
        // Фиксируем профиль до разового подтверждения отпечатка.
        let favorite = (r.saved.is_none() && r.draft.favorite).then(|| server.clone());
        let challenge = match std::mem::replace(&mut r.phase, Phase::Form) {
            Phase::Challenge(conn, prompt) => Some((conn, prompt)),
            Phase::Fingerprint(value) => {
                server.fingerprint = Some(value);
                None
            }
            _ => None,
        };
        let recover = r.saved.is_some() || server.id.is_some();
        let job = async move {
            let handshake = async {
                if let Some((conn, prompt)) = challenge {
                    return match session::resume_with_secret(
                        &conn,
                        &server,
                        &SessionAuth::default(),
                        &prompt,
                        &secret,
                    )
                    .await?
                    {
                        true => Ok(ConnectOutcome::Ready(conn)),
                        false => Err(SshError::AuthRejected),
                    };
                }
                if recover {
                    secrets::ensure_recovered(&config::load()).await;
                }
                session::connect(&server, &auth).await
            };
            tokio::time::timeout(Duration::from_secs(45), handshake)
                .await
                .map_err(|_| "common.tcpTimeout".to_owned())?
                .map_err(|e| match e {
                    SshError::AuthRejected => "terminal.authFailed".into(),
                    SshError::PrivateKey(e) => e.localized(),
                    SshError::VaultLocked => "errors.vaultLocked".into(),
                    _ => "common.networkError".into(),
                })
        };
        self.request(
            tab,
            job,
            move |this, outcome, window, cx| {
                let r = this.remotes.get_mut(&tab).unwrap();
                if !matches!(outcome, ConnectOutcome::NeedsFingerprint { .. }) {
                    r.secret.update(cx, |s, cx| {
                        s.set_value("", window, cx);
                        s.set_masked(true, window, cx);
                    });
                }
                r.phase = match outcome {
                    ConnectOutcome::NeedsFingerprint { fingerprint } => {
                        Phase::Fingerprint(fingerprint)
                    }
                    ConnectOutcome::NeedsSecret { connection, prompt } => {
                        Phase::Challenge(connection, prompt)
                    }
                    ConnectOutcome::Ready(conn) => Phase::Ready(conn),
                };
                if let Some(item) = favorite
                    && matches!(r.phase, Phase::Ready(_))
                {
                    r.save_preview(&mut this.config, item);
                }
                if r.files && matches!(r.phase, Phase::Ready(_)) {
                    let path = r.profile(cx).sftp_default_directory.unwrap_or_default();
                    this.browse(tab, path, window, cx);
                }
            },
            window,
            cx,
        );
    }

    fn execute(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.remotes.get(&tab) else {
            return;
        };
        if r.pending.is_some() {
            return;
        }
        let Phase::Ready(conn) = &r.phase else { return };
        let command = r.command.read(cx).value().to_string();
        if r.files || command.trim().is_empty() {
            return;
        }
        r.command.update(cx, |s, cx| s.set_value("", window, cx));
        let conn = conn.clone();
        self.request(
            tab,
            async move {
                session::exec(&conn, &command)
                    .await
                    .map_err(|_| "errors.shellError".to_owned())
            },
            move |this, result, _, _| {
                let warning = if result.output_truncated {
                    this.t("gpui.truncated")
                } else {
                    String::new()
                };
                this.remotes.get_mut(&tab).unwrap().output = format!(
                    "{}{}\n\n[{}]  {warning}",
                    result.stdout,
                    result.stderr,
                    result.code.unwrap_or_default()
                );
            },
            window,
            cx,
        );
    }

    fn browse(&mut self, tab: usize, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.remotes.get(&tab) else {
            return;
        };
        let Phase::Ready(conn) = &r.phase else { return };
        let conn = conn.clone();
        self.request(
            tab,
            async move {
                tokio::time::timeout(Duration::from_secs(45), async {
                    let sftp = subsystem::open_subsystem(&conn)
                        .await
                        .map_err(|_| "errors.sftpClientNotFound".to_owned())?;
                    let path = files::realpath(&sftp, if path.is_empty() { "." } else { &path })
                        .await
                        .map_err(|_| "common.error".to_owned())?;
                    let entries = files::readdir(&sftp, &path).await?;
                    Ok(Directory { path, entries })
                })
                .await
                .map_err(|_| "common.tcpTimeout".to_owned())?
            },
            move |this, dir, _, _| this.remotes.get_mut(&tab).unwrap().dir = dir,
            window,
            cx,
        );
    }
}

impl Remote {
    pub fn title(&self, client: &Client, cx: &App) -> String {
        if self.saved.is_none() && matches!(self.phase, Phase::Form) {
            if let Some(server) = &self.draft.original {
                return client.t("tabs.editConnection").replace(
                    "{name}",
                    if server.name.is_empty() {
                        &server.host
                    } else {
                        &server.name
                    },
                );
            }
            return client.t("tabs.connection");
        }
        let label = self.saved.as_ref().map_or_else(
            || {
                let host = self.host.read(cx).value();
                let label = self.draft.name.read(cx).value();
                if !label.trim().is_empty() {
                    return label.to_string();
                }
                if host.is_empty() {
                    client.t("gpui.quick")
                } else {
                    host.to_string()
                }
            },
            |s| {
                if s.name.is_empty() {
                    s.host.clone()
                } else {
                    s.name.clone()
                }
            },
        );
        if self.files {
            client.t("tabs.sftp").replace("{name}", &label)
        } else {
            label
        }
    }

    fn form(&self, c: &Client, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let p = c.ui.palette();
        let field = |key: &str, state: &Entity<InputState>| {
            div()
                .mb_3()
                .child(div().mb_1().child(c.t(key)))
                .child(Input::new(state))
        };
        let mut form = div().max_w(px(580.)).p_5().rounded_lg().bg(rgb(p.surface));
        if let Phase::Fingerprint(new) = &self.phase {
            let previous = self.profile(cx).fingerprint;
            form = form.child(div().mb_3().font_weight(FontWeight::BOLD).child(c.t(
                if previous.is_some() {
                    "terminal.fingerprintChangedTitle"
                } else {
                    "terminal.fingerprintTitle"
                },
            )));
            if let Some(old) = previous {
                form = form.child(c.t("terminal.fingerprintChangedWarning")).child(
                    div()
                        .my_2()
                        .child(format!("{}   {old}", c.t("terminal.fingerprintPrevious"))),
                );
            }
            return form
                .child(
                    div()
                        .my_3()
                        .child(format!("{}   {new}", c.t("terminal.fingerprintNew"))),
                )
                .child(c.t("gpui.trust"))
                .child(
                    div()
                        .mt_4()
                        .flex()
                        .gap_3()
                        .child(
                            c.button("reject", c.t("terminal.fingerprintReject"), false)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.close_remote(tab, cx)),
                                ),
                        )
                        .child(
                            c.button("confirm", c.t("terminal.fingerprintAccept"), true)
                                .on_click(
                                    cx.listener(move |this, _, w, cx| this.connect(tab, w, cx)),
                                ),
                        ),
                );
        }
        let challenge = matches!(self.phase, Phase::Challenge(..));

        if !challenge && self.saved.as_ref().is_none_or(|s| s.user_name().is_empty()) {
            form = form.child(field("connection.user", &self.user));
        }
        if let Phase::Challenge(_, SecretPrompt::Password { prompts, .. }) = &self.phase {
            form = form.child(prompts.join(" "));
        }
        let key = !challenge && self.saved.as_ref().is_some_and(SshConfig::auth_type_is_key);
        form = form.child(field(
            if key {
                "terminal.authPassphrase"
            } else {
                "connection.password"
            },
            &self.secret,
        ));
        let mut actions = div().flex().gap_3();
        for files in [false, true] {
            if challenge && self.files != files {
                continue;
            }
            actions = actions.child(
                c.button(
                    if files { "sftp" } else { "ssh" },
                    if files { "SFTP" } else { "SSH" },
                    self.files == files,
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.remotes.get_mut(&tab).unwrap().files = files;
                    this.connect(tab, w, cx);
                })),
            );
        }
        form.child(actions)
    }

    fn ready(&self, c: &Client, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let mut body = column().flex_1().min_h_0();
        let p = c.ui.palette();
        let mut tabs = row()
            .gap(px(8.))
            .p(px(10.))
            .border_b_1()
            .border_color(rgba(p.border))
            .child(
                icon(
                    if self.files {
                        "folder-open"
                    } else {
                        "terminal"
                    },
                    18.,
                )
                .text_color(rgb(p.accent)),
            )
            .child(div().truncate().flex_1().child(self.title(c, cx)));
        for files in [false, true] {
            tabs = tabs.child(
                c.button(
                    ("mode", files as usize),
                    c.t(if files { "gpui.files" } else { "gpui.console" }),
                    self.files == files,
                )
                .on_click(cx.listener(move |this, _, w, cx| {
                    let r = this.remotes.get_mut(&tab).unwrap();
                    if r.pending.is_some() {
                        return;
                    }
                    r.files = files;
                    if files && r.dir.path.is_empty() {
                        let path = r.profile(cx).sftp_default_directory.unwrap_or_default();
                        this.browse(tab, path, w, cx);
                    }
                    cx.notify();
                })),
            );
        }
        body = body.child(tabs);
        if !self.files {
            let terminal = if c.config.terminal_theme == "Interface" {
                p
            } else {
                c.ui.themes
                    .iter()
                    .find(|t| t.name == c.config.terminal_theme)
                    .unwrap_or(p)
            };
            return body
                .gap(px(8.))
                .pb(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_scrollbar()
                        .id(("output", tab))
                        .px(px(10.))
                        .py(px(6.))
                        .bg(rgb(terminal.background))
                        .text_color(rgb(terminal.text))
                        .font_family(c.config.terminal_font_name.clone())
                        .text_size(px(c.config.terminal_font_size.clamp(8, 32) as f32))
                        .child(self.output.clone()),
                )
                .child(
                    div()
                        .px(px(10.))
                        .text_color(rgb(p.muted))
                        .child(c.t("gpui.command")),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .px(px(10.))
                        .child(div().flex_1().child(c.text_input(&self.command, 8.)))
                        .child(
                            c.button("run", c.t("gpui.run"), true).on_click(
                                cx.listener(move |this, _, w, cx| this.execute(tab, w, cx)),
                            ),
                        ),
                );
        }
        body.child(self.file_browser(c, cx))
    }

    pub fn view(&self, c: &Client, window: &Window, cx: &Context<Client>) -> Div {
        if self.saved.is_none() && matches!(self.phase, Phase::Form) && self.pending.is_none() {
            return self.connection_view(c, window, cx);
        }
        let mut panel = column().flex_1().min_w_0().min_h_0().gap(px(12.));
        let host = self.host.read(cx).value();
        let name = if host.is_empty() {
            self.title(c, cx)
        } else {
            format!(
                "{}@{}:{}",
                self.user.read(cx).value(),
                host,
                self.port.read(cx).value()
            )
        };
        if !matches!(self.phase, Phase::Ready(_)) {
            panel = panel.justify_center().items_center().p(px(24.)).child(
                row()
                    .gap(px(16.))
                    .child(os_icon(
                        self.saved
                            .as_ref()
                            .and_then(|s| s.os_pretty_name.as_deref())
                            .unwrap_or(""),
                        48.,
                    ))
                    .child(
                        column()
                            .child(
                                div()
                                    .text_size(px(c.font() + 8.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title(c, cx)),
                            )
                            .child(div().text_color(rgb(c.ui.palette().muted)).child(name)),
                    ),
            );
        }
        if let Some(key) = &self.error {
            panel = panel.child(c.t(key));
        }
        if self.pending.is_some() {
            panel = panel.child(c.t("common.loading"));
        }
        if matches!(self.phase, Phase::Ready(_)) {
            panel = panel.child(self.ready(c, cx));
        } else if self.pending.is_none() {
            panel = panel.child(
                div()
                    .min_h_0()
                    .max_w(px(580.))
                    .w_full()
                    .overflow_y_scrollbar()
                    .id("auth")
                    .child(self.form(c, cx)),
            );
        }
        panel
    }
}
