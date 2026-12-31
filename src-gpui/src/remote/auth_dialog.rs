use super::*;
use yassh_gpui::{config::EncryptedSecret, keys, vault};

const MAX_ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AuthKind {
    Login,
    Password,
    Passphrase,
}

pub(super) enum AuthKey {
    Encrypted(EncryptedSecret),
    File(String),
}

impl AuthKey {
    pub(super) fn apply(&self, server: &mut SshConfig) {
        server.auth_type = Some("key".into());
        server.private_key_path = None;
        server.private_key = None;
        match self {
            Self::Encrypted(key) => server.private_key = serde_json::to_value(key).ok(),
            Self::File(path) => server.private_key_path = Some(path.clone()),
        }
    }

    fn from_content(text: &str, path: Option<String>) -> Result<Self, &'static str> {
        if !keys::is_supported_private_key_format(text) {
            return Err("errors.invalidPrivateKey");
        }
        if !vault::is_unlocked() {
            return path.map(Self::File).ok_or("errors.vaultLocked");
        }
        vault::encrypt(text)
            .map(Self::Encrypted)
            .map_err(|_| "errors.privateKeyEncryptFailed")
    }
}

#[derive(Default)]
pub(super) struct AuthDialog {
    pub key_tab: bool,
    pub key_draft: Option<AuthKey>,
    pub selected_key: Option<AuthKey>,
    pub entered: Option<SessionAuth>,
    attempts: u8,
    pub submitting: Option<AuthKind>,
    key_error: Option<&'static str>,
}

impl AuthDialog {
    pub(super) fn begin(&mut self, kind: Option<AuthKind>) {
        if self.attempts >= MAX_ATTEMPTS {
            self.attempts = 0;
        }
        self.submitting = kind;
    }

    pub(super) fn rejected(&mut self, error: &str, had_input: bool) {
        if had_input {
            self.attempts += 1;
        }
        if error == "terminal.authFailed" {
            self.selected_key = None;
        }
        self.key_tab = false;
        self.key_error = None;
    }

    pub(super) fn challenge(&mut self, entered: SessionAuth) {
        self.entered = Some(entered);
        self.attempts = 0;
        self.key_tab = false;
    }

    fn set_key(&mut self, result: Result<AuthKey, &'static str>) {
        match result {
            Ok(key) => {
                self.key_draft = Some(key);
                self.key_error = None;
            }
            Err(key) => self.key_error = Some(key),
        }
    }
}

impl Client {
    pub(super) fn submit_remote_auth(
        &mut self,
        tab: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get(&tab) else {
            return;
        };
        if remote.pending.is_some() || remote.ssh_connect_requested {
            return;
        }
        if let Some(kind) = remote.auth_kind()
            && !remote.can_submit_auth(kind, cx)
        {
            return;
        }
        self.connect(tab, w, cx);
    }

    fn pick_auth_key(&mut self, tab: usize, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut files))) = picker.await else {
                return;
            };
            let Some(path) = files.pop() else { return };
            let result = runtime
                .spawn_blocking(move || {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|_| "errors.readPrivateKeyFailed")?;
                    AuthKey::from_content(&text, Some(path.to_string_lossy().into_owned()))
                })
                .await
                .unwrap_or(Err("errors.readPrivateKeyFailed"));
            let _ = this.update(cx, |this, cx| {
                if let Some(remote) = this.remotes.get_mut(&tab)
                    && remote.auth_dialog.key_tab
                    && remote.pending.is_none()
                {
                    remote.auth_dialog.set_key(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Remote {
    pub(super) fn needs_login(&self) -> bool {
        matches!(self.phase, Phase::Form)
            && (self.error.as_deref() == Some("terminal.loginRequired")
                || (self.terminal.is_none()
                    && !self.sftp_started
                    && self
                        .saved
                        .as_ref()
                        .is_some_and(|s| s.user_name().is_empty())))
    }

    pub(super) fn auth_kind(&self) -> Option<AuthKind> {
        if let Some(kind) = self.auth_dialog.submitting {
            return Some(kind);
        }
        if self.auth_dialog.attempts >= MAX_ATTEMPTS {
            return None;
        }
        if self.needs_login() {
            return Some(AuthKind::Login);
        }
        match (&self.phase, self.error.as_deref()) {
            (Phase::Challenge(_, SecretPrompt::Passphrase), _)
            | (Phase::Form, Some("errors.keyPassphraseRequired")) => Some(AuthKind::Passphrase),
            (Phase::Challenge(_, SecretPrompt::Password { .. }), _)
            | (Phase::Form, Some("terminal.authFailed")) => Some(AuthKind::Password),
            _ => None,
        }
    }

    pub(super) fn focus_auth(&self, w: &mut Window, cx: &mut App) {
        if self.auth_dialog.key_tab {
            self.fingerprint_focus.focus(w, cx);
        } else {
            let field = if self.needs_login() {
                &self.user
            } else {
                &self.secret
            };
            field.update(cx, |input, cx| input.focus(w, cx));
        }
    }

    fn can_submit_auth(&self, kind: AuthKind, cx: &App) -> bool {
        if kind == AuthKind::Login {
            !self.user.read(cx).value().trim().is_empty()
        } else if self.auth_dialog.key_tab {
            self.auth_dialog.key_draft.is_some()
        } else {
            !self.secret.read(cx).value().is_empty()
        }
    }

    pub(super) fn auth_form(&self, c: &Client, kind: AuthKind, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let server = self.profile(cx);
        let p = c.ui.palette();
        let login = kind == AuthKind::Login;
        let dialog = &self.auth_dialog;
        let busy = self.pending.is_some() || self.ssh_connect_requested;
        let can_submit = !busy && self.can_submit_auth(kind, cx);
        let mut will_save = self.saved.as_ref().map_or(self.draft.favorite, |saved| {
            c.config
                .favorites
                .iter()
                .any(|s| catalog::same_server(s, saved))
        });
        let mut label = c.t(match kind {
            AuthKind::Login => "connection.user",
            AuthKind::Password => "terminal.authPassword",
            AuthKind::Passphrase => "terminal.authPassphrase",
        });
        let mut form = column()
            .id(("remote-auth", tab))
            .track_focus(&self.fingerprint_focus)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| {
                if busy {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => this.close_remote(tab, cx),
                    "enter" => this.submit_remote_auth(tab, w, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .w(px(480.))
            .max_w(relative(0.90))
            .max_h(relative(0.96))
            .overflow_y_scroll()
            .px(px(24.))
            .pt(px(20.))
            .pb(px(24.))
            .gap(px(16.))
            .text_color(rgb(p.text))
            .child(
                div()
                    .text_size(px(c.font() * 1.2))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(c.t(if login {
                        "terminal.loginRequired"
                    } else {
                        "terminal.authTitle"
                    })),
            )
            .child(sftp_connection::server_bubble(c, &server));

        if let Phase::Challenge(
            _,
            SecretPrompt::Password {
                name,
                instructions,
                prompts,
                reusable,
            },
        ) = &self.phase
        {
            if let Some(prompt) = prompts.first().filter(|value| !value.trim().is_empty()) {
                label.clone_from(prompt);
            }
            will_save &= *reusable || dialog.key_tab;
            for text in [name, instructions]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
            {
                form = form.child(
                    div()
                        .text_color(rgb(p.muted))
                        .text_size(px((c.font() * 0.9).max(10.)))
                        .whitespace_normal()
                        .child(text.clone()),
                );
            }
        }
        if dialog.attempts > 0 && !busy {
            let hint = c
                .t("terminal.authRetryHint")
                .replace("{n}", &(dialog.attempts + 1).to_string())
                .replace("{max}", &MAX_ATTEMPTS.to_string());
            form = form.child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .text_size(px((c.font() * 0.9).max(10.)))
                    .bg(rgb(0xdc2626))
                    .text_color(rgb(0xffffff))
                    .child(hint),
            );
        }
        if !login {
            form = form.child(self.auth_tabs(c, kind, busy, cx));
        }
        let field = column()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px((c.font() * 0.93).max(10.)))
                    .child(if dialog.key_tab {
                        c.t("terminal.authPrivateKey")
                    } else {
                        label
                    }),
            );
        form = form.child(if login {
            field.child(c.text_input(&self.user, 10.).disabled(busy))
        } else if dialog.key_tab {
            field.child(self.auth_key_field(c, cx))
        } else {
            field.child(self.secret_input(c, 10., busy, cx))
        });
        let submit_label = if busy {
            "terminal.connecting"
        } else if login && will_save {
            "terminal.loginContinueAndSave"
        } else if login {
            "terminal.loginContinue"
        } else if will_save {
            "terminal.authConnectAndSave"
        } else {
            "common.connect"
        };
        let buttons = row()
            .gap(px(10.))
            .child(
                c.button("auth-cancel", c.t("common.cancel"), false)
                    .flex_1()
                    .min_w_0()
                    .h_auto()
                    .p(px(10.))
                    .when(busy, |d| d.opacity(0.5).cursor_default())
                    .when(!busy, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| this.close_remote(tab, cx)))
                    }),
            )
            .child(
                c.button("auth-submit", c.t(submit_label), true)
                    .flex_1()
                    .min_w_0()
                    .h_auto()
                    .p(px(10.))
                    .text_center()
                    .whitespace_normal()
                    .when(!can_submit, |d| d.opacity(0.5).cursor_default())
                    .when(can_submit, |d| {
                        d.on_click(
                            cx.listener(move |this, _, w, cx| this.submit_remote_auth(tab, w, cx)),
                        )
                    }),
            );
        center()
            .size_full()
            .bg(rgb(p.background))
            .child(form.child(buttons))
    }

    fn auth_tabs(&self, c: &Client, kind: AuthKind, busy: bool, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let p = c.ui.palette();
        let text = p.text;
        let hover = Hsla::from(rgb(p.hover)).blend(rgba((text << 8) | 16).into());
        let mut tabs = row()
            .gap(px(4.))
            .p(px(4.))
            .bg(rgb(p.hover))
            .rounded(px(10.));
        let label = if kind == AuthKind::Passphrase {
            "terminal.authPassphraseTab"
        } else {
            "terminal.authPasswordTab"
        };
        for (key_tab, label) in [(false, label), (true, "terminal.authKeyTab")] {
            let active = key_tab == self.auth_dialog.key_tab;
            tabs = tabs.child(
                center()
                    .id(label)
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .py(px(8.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(c.small_font(1.)))
                    .text_color(rgb(p.muted))
                    .when(active, |d| d.bg(rgb(p.primary)).text_color(rgb(0xffffff)))
                    .when(key_tab, |d| d.child(icon("key-round", 15.)))
                    .child(c.t(label))
                    .when(!busy && !active, |d| {
                        d.cursor_pointer()
                            .hover(move |d| d.bg(hover).text_color(rgb(text)))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                let remote = &mut this.remotes.get_mut(&tab).unwrap();
                                remote.auth_dialog.key_tab = key_tab;
                                remote.focus_auth(w, cx);
                                cx.notify();
                            }))
                    }),
            );
        }
        tabs
    }

    fn auth_key_field(&self, c: &Client, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        if self.pending.is_some() || self.auth_dialog.key_draft.is_some() {
            let busy = self.pending.is_some();
            return column()
                .gap(px(10.))
                .child(
                    div()
                        .text_color(rgb(0x22c55e))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(c.t("connection.keySaved")),
                )
                .child(
                    row().child(
                        Client::button_with_colors(
                            "auth-key-delete",
                            icon("trash-2", 16.),
                            rgb(0xef4444),
                            rgb(0xffffff),
                            rgb(0xdc2626).into(),
                        )
                        .rounded(px(6.))
                        .child(c.t("common.delete"))
                        .when(busy, |d| d.opacity(0.5).cursor_default())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if busy {
                                return;
                            }
                            this.remotes.get_mut(&tab).unwrap().auth_dialog.key_draft = None;
                            cx.notify();
                        })),
                    ),
                );
        }
        column()
            .gap(px(8.))
            .child(
                row()
                    .mt(px(4.))
                    .gap(px(10.))
                    .justify_center()
                    .flex_wrap()
                    .child(
                        c.button("auth-key-load", icon("folder-open", 16.), false)
                            .rounded(px(6.))
                            .child(c.t("connection.loadFromFile"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.pick_auth_key(tab, cx)),
                            ),
                    )
                    .child(
                        c.button("auth-key-paste", icon("copy", 16.), false)
                            .rounded(px(6.))
                            .child(c.t("connection.pasteFromClipboard"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let result = cx
                                    .read_from_clipboard()
                                    .and_then(|item| item.text())
                                    .filter(|text| !text.trim().is_empty())
                                    .ok_or("errors.clipboardEmpty")
                                    .and_then(|text| AuthKey::from_content(&text, None));
                                this.remotes
                                    .get_mut(&tab)
                                    .unwrap()
                                    .auth_dialog
                                    .set_key(result);
                                cx.notify();
                            })),
                    ),
            )
            .when_some(self.auth_dialog.key_error, |d, key| {
                d.child(div().text_color(rgb(0xef4444)).child(c.t(key)))
            })
    }
}
