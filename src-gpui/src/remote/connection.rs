use super::*;

pub(super) struct Draft {
    pub name: Entity<InputState>,
    pub favorite: bool,
    category: String,
    pub(super) directory: Entity<InputState>,
    key: bool,
    key_path: Option<String>,
    advanced: bool,
    pub original: Option<SshConfig>,
}
impl Draft {
    pub fn new(c: &Client, w: &mut Window, cx: &mut Context<Client>) -> Self {
        Self {
            name: cx
                .new(|cx| InputState::new(w, cx).placeholder(c.t("connection.namePlaceholder"))),
            favorite: true,
            category: String::new(),
            directory: cx.new(|cx| InputState::new(w, cx).placeholder("/var/www")),
            key: false,
            key_path: None,
            advanced: false,
            original: None,
        }
    }
}

// Only the visible form belongs to the session maps and contributes a tab.
pub(crate) enum InactiveForm {
    Ssh(Box<Remote>),
    S3(Box<crate::s3_tab::S3Tab>),
}

impl Remote {
    fn can_switch_protocol(&self) -> bool {
        self.saved.is_none()
            && self.draft.original.is_none()
            && !self.files
            && self.pending.is_none()
            && self.terminal.is_none()
            && matches!(self.phase, Phase::Form)
    }
}

impl Client {
    fn switch_protocol(&mut self, tab: usize, to_s3: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Remote(tab) {
            return;
        }
        if to_s3 {
            if !self
                .remotes
                .get(&tab)
                .is_some_and(Remote::can_switch_protocol)
            {
                return;
            }
            let ssh = self.remotes.remove(&tab).unwrap();
            ssh.secret
                .update(cx, |field, cx| field.set_masked(true, w, cx));
            let s3 = match self
                .inactive_forms
                .insert(tab, InactiveForm::Ssh(Box::new(ssh)))
            {
                Some(InactiveForm::S3(form)) => *form,
                _ => self.new_s3_tab(tab, None, w, cx),
            };
            self.s3_tabs.insert(tab, s3);
        } else {
            if !self
                .s3_tabs
                .get(&tab)
                .is_some_and(|s3| s3.can_switch_protocol())
            {
                return;
            }
            let Some(InactiveForm::Ssh(ssh)) = self.inactive_forms.remove(&tab) else {
                return;
            };
            let s3 = self.s3_tabs.remove(&tab).unwrap();
            s3.mask_secret(w, cx);
            self.inactive_forms
                .insert(tab, InactiveForm::S3(Box::new(s3)));
            self.remotes.insert(tab, *ssh);
        }
        cx.notify();
    }

    pub(crate) fn connection_header(
        &self,
        tab: usize,
        switchable: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ui.palette();
        let s3 = self.s3_tabs.contains_key(&tab);
        let title = if s3 && !switchable {
            "s3.connectionTitle"
        } else {
            "connection.title"
        };
        let subtitle = match (switchable, s3) {
            (true, true) => "connection.s3Hint",
            (true, false) => "connection.sshHint",
            (false, true) => "s3.subtitle",
            (false, false) => "connection.subtitle",
        };
        row()
            .gap(px(14.))
            .mb(px(20.))
            .child(
                center()
                    .size(px(50.))
                    .rounded(px(12.))
                    .bg(rgb(p.primary))
                    .text_color(rgb(0xffffff))
                    .child(icon(if s3 { "box" } else { "server" }, 28.)),
            )
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(self.font() * 1.5))
                            .child(self.t(title)),
                    )
                    .child(div().text_color(rgb(p.muted)).child(self.t(subtitle))),
            )
            .when(switchable, |d| {
                let mut selector = row()
                    .id(("connection-protocol", tab))
                    .role(Role::TabList)
                    .aria_label(self.t("connection.protocol"))
                    .flex_none()
                    .rounded(px(11.))
                    .p(px(3.))
                    .bg(rgb(p.surface))
                    .gap(px(2.));
                for (id, label, to_s3) in
                    [("protocol-ssh", "SSH", false), ("protocol-s3", "S3", true)]
                {
                    let selected = s3 == to_s3;
                    selector = selector.child(
                        center()
                            .id(id)
                            .role(Role::Tab)
                            .aria_label(label)
                            .aria_selected(selected)
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|d| {
                                d.border_2().border_color(rgb(if selected {
                                    0xffffff
                                } else {
                                    p.text
                                }))
                            })
                            .w(px((self.font() * 3.5).max(58.)))
                            .h(px((self.font() * 1.5 + 10.).max(34.)))
                            .rounded(px(8.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(self.font().max(12.)))
                            .when(selected, |d| d.bg(rgb(p.primary)).text_color(rgb(0xffffff)))
                            .when(!selected, |d| {
                                d.cursor_pointer()
                                    .text_color(rgb(p.muted))
                                    .hover(move |d| d.bg(rgb(p.hover)).text_color(rgb(p.text)))
                            })
                            .child(label)
                            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                                if event.keystroke.modifiers.modified() {
                                    return;
                                }
                                let target = match event.keystroke.key.as_str() {
                                    "left" => false,
                                    "right" => true,
                                    _ => return,
                                };
                                if target != to_s3 {
                                    if target {
                                        w.focus_next(cx);
                                    } else {
                                        w.focus_prev(cx);
                                    }
                                }
                                this.switch_protocol(tab, target, w, cx);
                                cx.stop_propagation();
                            }))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.switch_protocol(tab, to_s3, w, cx)
                            })),
                    );
                }
                d.child(selector)
            })
    }

    pub fn edit_favorite(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.edit_connection(self.config.favorites[index].clone(), w, cx);
    }

    pub fn edit_connection(&mut self, s: SshConfig, w: &mut Window, cx: &mut Context<Self>) {
        if s.s3.is_some() {
            self.open_s3(Some(s), true, w, cx);
            return;
        }
        let tab = self.next_tab;
        self.open_remote(None, false, w, cx);
        let remote = self.remotes.get_mut(&tab).unwrap();
        let d = &mut remote.draft;
        for (input, value) in [
            (&d.name, s.name.clone()),
            (&remote.host, s.host.clone()),
            (&remote.port, s.effective_port().to_string()),
            (&remote.user, s.user.clone()),
            (
                &d.directory,
                s.sftp_default_directory.clone().unwrap_or_default(),
            ),
        ] {
            input.update(cx, |field, cx| field.set_value(value, w, cx));
        }
        d.category = s.category_id.clone().unwrap_or_default();
        d.key = s.auth_type_is_key();
        d.original = Some(s);
    }
}

impl Remote {
    pub(super) fn store_profile(
        config: &mut AppConfig,
        original: Option<&SshConfig>,
        mut item: SshConfig,
    ) {
        if !config
            .server_categories
            .iter()
            .any(|g| Some(&g.id) == item.category_id.as_ref())
        {
            item.category_id = None;
        }
        if let Some(original) = original
            && let Some(server) = config.favorites.iter_mut().find(|s| catalog::same_server(s, original))
        {
            if item.category_id == original.category_id { item.category_id.clone_from(&server.category_id); }
            if item.host == server.host && item.effective_port() == server.effective_port() {
                if item.fingerprint == original.fingerprint {
                    item.fingerprint.clone_from(&server.fingerprint);
                }
                // ОС могла определиться, пока форма редактирования была открыта.
                item.os_pretty_name.clone_from(&server.os_pretty_name);
            }
            *server = item;
        } else if original.is_none() {
            config.favorites.push(item);
        }
    }
    fn same_endpoint(&self, cx: &App) -> bool {
        self.draft.original.as_ref().is_some_and(|s| {
            s.host == self.host.read(cx).value().trim()
                && Some(s.effective_port()) == self.port.read(cx).value().trim().parse().ok()
                && s.user == self.user.read(cx).value().trim()
        })
    }
    fn existing_key(&self, cx: &App) -> bool {
        self.same_endpoint(cx)
            && self.draft.original.as_ref().is_some_and(|s| {
                s.auth_type_is_key() && (s.private_key.is_some() || s.private_key_path.is_some())
            })
    }

    pub(super) fn profile(&self, cx: &App) -> SshConfig {
        let d = &self.draft;
        let mut server = self.saved.clone().unwrap_or_else(|| {
            let path = d.directory.read(cx).value().trim().to_owned();
            SshConfig {
                name: d.name.read(cx).value().trim().into(),
                os_pretty_name: self.unsaved_os.clone(),
                category_id: (!d.category.is_empty()).then(|| d.category.clone()),
                sftp_default_directory: (!path.is_empty()).then_some(path),
                auth_type: Some(if d.key { "key" } else { "password" }.into()),
                private_key_path: if d.key { d.key_path.clone() } else { None },
                ..Default::default()
            }
        });
        server.host = self.host.read(cx).value().trim().into();
        server.port = self
            .port
            .read(cx)
            .value()
            .trim()
            .parse()
            .unwrap_or_default();
        server.user = self.user.read(cx).value().trim().into();
        if self.saved.is_none() && let Some(old) = &d.original {
            if server.os_pretty_name.is_none()
                && server.host == old.host && server.effective_port() == old.effective_port()
            {
                server.os_pretty_name.clone_from(&old.os_pretty_name);
            }
            // Смена пользователя сохраняет иконку, но не авторизацию и доверие.
            if !self.same_endpoint(cx) {
                return server;
            }
            server.fingerprint = old.fingerprint.clone();
            if old.auth_type_is_key() == d.key && d.key_path.is_none() {
                return SshConfig {
                    name: server.name,
                    os_pretty_name: server.os_pretty_name,
                    category_id: server.category_id,
                    sftp_default_directory: server.sftp_default_directory,
                    ..old.clone()
                };
            }
        }
        server
    }
    fn profile_for_save(&self, cx: &App) -> SshConfig {
        let mut server = self.profile(cx);
        let value = self.secret.read(cx).value();
        if !value.is_empty() {
            if server.auth_type_is_key() {
                server.key_passphrase = Some(value.to_string());
            } else {
                server.password = Some(value.to_string());
            }
        }
        server
    }

    pub(super) fn secret_input(
        &self,
        c: &Client,
        padding: f32,
        busy: bool,
        cx: &Context<Client>,
    ) -> Div {
        let tab = self.tab;
        let masked = self.secret.read(cx).presentation().is_masked();
        row()
            .relative()
            .child(
                div().flex_1().min_w_0()
                    .child(c.text_input(&self.secret, padding).pr(px(40.)).disabled(busy)),
            )
            .child(
                c.icon_button("show-secret", if masked { "eye" } else { "eye-off" }, 18.,
                    c.t(if masked { "connection.showSecret" } else { "connection.hideSecret" }))
                    .absolute()
                    .right(px(5.))
                    .opacity(0.5)
                    .hover(|d| d.opacity(1.))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if busy {
                            return;
                        }
                        this.remotes[&tab].secret.update(cx, |s, cx| {
                            s.set_masked(!masked, w, cx);
                            s.focus(w, cx);
                        });
                        cx.notify();
                    })),
            )
    }

    fn general(&self, c: &Client, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let p = c.ui.palette();
        let d = &self.draft;
        let title = |key: &str| {
            div()
                .text_color(rgb(p.muted))
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(c.small_font(2.)))
                .mb(px(10.))
                .child(c.t(key).to_uppercase())
        };
        let label = |key: &str| div().font_weight(FontWeight::SEMIBOLD).child(c.t(key));
        let field = |key: &str, state: &Entity<InputState>| {
            column()
                .min_w_0()
                .gap(px(if key == "connection.name" { 8. } else { 4. }))
                .child(label(key))
                .child(c.text_input(state, if key == "connection.name" { 10. } else { 8. }))
        };
        let line = || {
            row()
                .py(px(8.))
                .gap(px(10.))
                .justify_between()
                .border_b_1()
                .border_color(rgba(p.border))
        };
        let mut form = div().child(title("connection.general")).child(
            field("connection.name", &d.name)
                .py(px(8.))
                .border_b_1()
                .border_color(rgba(p.border)),
        );
        if !c.config.server_categories.is_empty() {
            let mut options = vec![(String::new(), c.t("home.uncategorized"))];
            options.extend(
                c.config
                    .server_categories
                    .iter()
                    .map(|cat| (cat.id.clone(), cat.name.clone())),
            );
            form = form.child(line().child(label("home.category")).child(c.select(
                &format!("category-{tab}"),
                280.,
                &d.category,
                options,
                cx,
                move |this, v, _, _| {
                    if let Some(remote) = this.remotes.get_mut(&tab) {
                        remote.draft.category = v;
                    }
                },
            )));
        }
        let auth = [
            ("password", "connection.password"),
            ("key", "connection.sshKey"),
        ]
        .map(|(k, label)| (k.into(), c.t(label)))
        .to_vec();
        form = form
            .child(
                row()
                    .gap(px(10.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(rgba(p.border))
                    .child(
                        field("connection.host", &self.host)
                            .flex_1()
                            .flex_basis(px(180.))
                            .flex_grow(3.),
                    )
                    .child(
                        field("connection.port", &self.port)
                            .w(px(100.))
                            .min_w(px(70.)),
                    )
                    .child(
                        field("connection.user", &self.user)
                            .flex_1()
                            .flex_basis(px(120.))
                            .flex_grow(2.),
                    ),
            )
            .child(title("connection.auth").mt(px(20.)))
            .child(line().child(label("connection.authType")).child(c.select(
                &format!("auth-type-{tab}"),
                180.,
                if d.key { "key" } else { "password" },
                auth,
                cx,
                move |this, v, w, cx| {
                    if let Some(r) = this.remotes.get_mut(&tab)
                        && r.draft.key != (v == "key")
                    {
                        r.draft.key = v == "key";
                        r.secret.update(cx, |s, cx| {
                            s.set_value("", w, cx);
                            s.set_masked(true, w, cx);
                        });
                    }
                },
            )));
        if d.key {
            let pick = c
                .button("key-file", icon("folder-open", 16.), false)
                .child(c.t("connection.loadFromFile"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    let picker = cx.prompt_for_paths(PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: None,
                    });
                    cx.spawn(async move |this, cx| {
                        if let Ok(Ok(Some(mut files))) = picker.await
                            && let Some(path) = files.pop()
                        {
                            let _ = this.update(cx, |this, cx| {
                                if let Some(remote) = this.remotes.get_mut(&tab) {
                                    remote.draft.key_path =
                                        Some(path.to_string_lossy().into_owned());
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .detach();
                }));
            form = form.child(line().child(label("connection.privateKey")).child(
                if d.key_path.is_some() || self.existing_key(cx) {
                    row()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_color(rgb(0x22c55e))
                                .child(c.t("connection.keySaved")),
                        )
                        .when(d.key_path.is_some(), |d| {
                            d.child(c.button("clear-key", c.t("common.delete"), false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.remotes.get_mut(&tab).unwrap().draft.key_path = None;
                                    cx.notify();
                                }),
                            ))
                        })
                } else {
                    row().child(pick)
                },
            ));
        }
        let secret = column()
            .gap(px(8.))
            .py(px(8.))
            .border_b_1()
            .border_color(rgba(p.border))
            .child(label(if d.key {
                "terminal.authPassphrase"
            } else {
                "connection.password"
            }))
            .child(self.secret_input(c, 8., false, cx));
        form.child(secret).child(
            row()
                .py(px(8.))
                .gap(px(16.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .child(label("connection.saveToFavorites"))
                        .child(
                            div()
                                .text_size(px(c.small_font(1.)))
                                .text_color(rgb(p.muted))
                                .child(c.t("connection.saveToFavoritesDesc")),
                        ),
                )
                .child(
                    c.switch(d.favorite)
                        .id("favorite")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let d = &mut this.remotes.get_mut(&tab).unwrap().draft;
                            d.favorite = !d.favorite;
                            cx.notify();
                        })),
                ),
        )
    }
    fn advanced(&self, c: &Client) -> Div {
        let muted = c.ui.palette().muted;
        let text = |title: &str, hint: &str| {
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(c.t(title)))
                .child(
                    div()
                        .text_size(px(c.small_font(1.)))
                        .text_color(rgb(muted))
                        .child(c.t(hint)),
                )
        };
        div()
            .child(
                div()
                    .mb(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(c.small_font(2.)))
                    .text_color(rgb(muted))
                    .child(c.t("connection.advanced").to_uppercase()),
            )
            .child(
                row()
                    .py(px(8.))
                    .border_b_1()
                    .border_color(rgba(c.ui.palette().border))
                    .opacity(0.6)
                    .child(text(
                        "connection.initialCommands",
                        "connection.initialCommandsDesc",
                    ))
                    .child(c.switch(false).id("initial-commands")),
            )
            .child(
                column()
                    .gap(px(8.))
                    .py(px(18.))
                    .child(text(
                        "connection.sftpDefaultDirectory",
                        "connection.sftpDefaultDirectoryDesc",
                    ))
                    .child(c.text_input(&self.draft.directory, 10.)),
            )
    }
    pub(super) fn connection_view(&self, c: &Client, window: &Window, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let p = c.ui.palette();
        let accent = p.accent;
        let mut tabs = row()
            .id(("ssh-sections", tab))
            .role(Role::TabList)
            .gap(px(8.))
            .mb(px(15.));
        for (advanced, label) in [
            (false, "connection.sectionConnection"),
            (true, "connection.sectionAdvanced"),
        ] {
            tabs = tabs.child(
                c.surface()
                    .id(label)
                    .role(Role::Tab)
                    .aria_selected(self.draft.advanced == advanced)
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|d| d.border_2().border_color(rgb(p.text)))
                    .flex_1()
                    .text_center()
                    .min_h(px(22. + c.font() * 1.5))
                    .py(px(10.))
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .hover(move |d| d.border_color(rgb(accent)))
                    .when(self.draft.advanced == advanced, |d| {
                        d.border_color(rgb(accent))
                            .bg(rgba((accent << 8) | 38))
                            .text_color(rgb(p.text))
                    })
                    .child(c.t(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remotes.get_mut(&tab).unwrap().draft.advanced = advanced;
                        cx.notify();
                    })),
            );
        }
        let valid = !self.host.read(cx).value().trim().is_empty()
            && self
                .port
                .read(cx)
                .value()
                .trim()
                .parse::<u16>()
                .is_ok_and(|v| v > 0)
            && (!self.draft.key || self.draft.key_path.is_some() || self.existing_key(cx));
        let actions = row().mt(px(25.)).gap(px(15.)).child(
            c.button("save-profile", icon("save", 20.), false)
                .role(Role::Button)
                .when(valid, |d| d.focusable().tab_stop(true)
                    .focus_visible(|d| d.border_2().border_color(rgb(p.text))))
                .flex_1()
                .h(px(28. + c.font() * 1.5))
                .child(c.t("common.save"))
                .when(!valid, |d| d.opacity(0.5).cursor_default())
                .when(valid, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        let remote = &this.remotes[&tab];
                        let original = remote.draft.original.clone();
                        let mut server = remote.profile_for_save(cx);
                        if server.id.as_deref().is_none_or(str::is_empty) {
                            server.id = Some(yassh_gpui::paths::new_uuid());
                        }
                        if original.as_ref().is_some_and(|original| !this.config.favorites.iter().any(|server| catalog::same_server(server, original))) {
                            this.remotes.get_mut(&tab).unwrap().error = Some("gpui.catalogConflict".into());
                            this.notify_error("common.error", "gpui.catalogConflict", cx);
                            return;
                        }
                        if this.edit_catalog(|config| Self::store_profile(config, original.as_ref(), server), cx) {
                            this.close_remote(tab, cx);
                        } else {
                            this.remotes.get_mut(&tab).unwrap().error = this.home_state.notice.map(str::to_owned);
                        }
                    }))
                }),
        );
        let actions = actions.child(
            c.button("ssh", icon("play", 20.), true)
                .role(Role::Button)
                .when(valid, |d| d.focusable().tab_stop(true)
                    .focus_visible(|d| d.border_2().border_color(rgb(0xffffff))))
                .flex_1()
                .child(c.t("connection.connect"))
                .h(px(28. + c.font() * 1.5))
                .when(!valid, |d| d.opacity(0.5).cursor_default())
                .when(valid, |d| {
                    d.on_click(cx.listener(move |this, _, w, cx| {
                        this.connect(tab, w, cx);
                    }))
                }),
        );
        let form = div()
            .w_full()
            .max_w(px(620.))
            .mx_auto()
            .p(px(
                (f32::from(window.viewport_size().width) * 0.03).clamp(16., 36.)
            ))
            .child(c.connection_header(tab, self.can_switch_protocol(), cx))
            .child(tabs)
            .child(
                c.surface()
                    .rounded(px(12.))
                    .p(px(15.))
                    .child(if self.draft.advanced {
                        self.advanced(c)
                    } else {
                        self.general(c, cx)
                    }),
            )
            .children(
                self.error
                    .as_ref()
                    .map(|e| div().mt(px(10.)).text_color(rgb(0xef4444)).child(c.t(e))),
            )
            .child(actions);
        div().flex_1().min_w_0().min_h_0().child(
            div()
                .size_full()
                .overflow_y_scrollbar()
                .id(("connection", tab))
                .child(form),
        )
    }
}
