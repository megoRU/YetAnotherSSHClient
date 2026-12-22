use super::*;

impl Client {
    pub(super) fn forward_tab_menu(
        &self,
        tab: usize,
        position: Point<Pixels>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (server, auth, label, glyph) = if let Some(forward) = self.forwards.get(&tab) {
            (forward.server().clone(), None, "common.edit", "pen")
        } else {
            let (server, auth) = self.remotes.get(&tab)?.forwarding_profile(cx)?;
            (server, Some(auth), "forward.title", "share-2")
        };
        let hover = self.ui.palette().hover;
        let menu = self
            .surface()
            .occlude()
            .min_w(px(200.))
            .rounded(px(12.))
            .p(px(6.))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.home_state.forward_tab_menu = None;
                cx.notify();
            }))
            .child(
                row()
                    .id(label)
                    .px(px(16.))
                    .py(px(10.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .text_size(px(self.font() - 1.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(glyph, 14.))
                    .child(self.t(label))
                    .cursor_pointer()
                    .hover(move |d| d.bg(rgb(hover)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.home_state.forward_tab_menu = None;
                        if let Some(auth) = &auth {
                            this.open_forward_for(server.clone(), auth.clone(), w, cx);
                        } else {
                            this.edit_connection(server.clone(), w, cx);
                        }
                    })),
            )
            .when(self.remotes.get(&tab).is_some_and(Remote::can_show_console), |menu| {
                menu.child(
                    row()
                        .id("remote-console")
                        .px(px(16.))
                        .py(px(10.))
                        .gap(px(10.))
                        .rounded(px(8.))
                        .text_size(px(self.font() - 1.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon("terminal", 14.))
                        .child(self.t("gpui.console"))
                        .cursor_pointer()
                        .hover(move |d| d.bg(rgb(hover)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.home_state.forward_tab_menu = None;
                            this.show_remote_console(tab, cx);
                            cx.notify();
                        })),
                )
            });
        Some(
            anchored()
                .position(position)
                .offset(point(px(2.), px(2.)))
                .snap_to_window_with_margin(px(8.))
                .child(menu)
                .into_any_element(),
        )
    }

    pub(super) fn server_menu(
        &self,
        index: usize,
        position: Point<Pixels>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let hover = self.ui.palette().hover;
        let mut menu = self
            .surface()
            .occlude()
            .min_w(px(200.))
            .rounded(px(12.))
            .p(px(6.))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.home_state.menu = None;
                cx.notify();
            }));
        for (glyph, label) in [
            ("play", "common.connect"),
            ("folder", "sftp.openSftp"),
            ("file-text", "mcp.openForMcp"),
            ("share-2", "forward.title"),
            ("pen", "common.edit"),
            ("copy", "common.duplicate"),
            ("trash-2", "common.delete"),
        ] {
            let item = row()
                .id(label)
                .px(px(16.))
                .py(px(10.))
                .gap(px(10.))
                .mb(px(2.))
                .rounded(px(8.))
                .text_size(px(self.font() - 1.))
                .font_weight(FontWeight::MEDIUM)
                .when(label == "common.delete", |d| d.text_color(rgb(0xef4444)))
                .child(icon(glyph, 14.))
                .child(self.t(label));
            menu = menu.child(
                item.cursor_pointer()
                    .hover(move |d| d.bg(rgb(hover)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.home_state.menu = None;
                        match label {
                            "common.connect" | "sftp.openSftp" => {
                                this.open_remote(Some(index), label == "sftp.openSftp", w, cx)
                            }
                            "common.edit" => this.edit_favorite(index, w, cx),
                            "mcp.openForMcp" => this.open_server_for_mcp(index, w, cx),
                            "forward.title" => this.open_forward(index, w, cx),
                            "common.duplicate" => {
                                let server = &this.config.favorites[index];
                                let name = if server.name.is_empty() {
                                    &server.host
                                } else {
                                    &server.name
                                };
                                let mut copy = server.clone();
                                copy.id = Some(yassh_gpui::paths::new_uuid());
                                copy.name = format!("{name} - {}", this.t("common.copySuffix"));
                                copy.fingerprint = None;
                                copy.password = None;
                                copy.key_passphrase = None;
                                if !copy.has_private_key_blob() {
                                    copy.private_key = None;
                                }
                                this.edit_catalog(|config| config.favorites.push(copy), cx);
                            }
                            "common.delete" => this.home_state.deleting_server = Some(index),
                            _ => {}
                        }
                        cx.notify();
                    })),
            );
        }
        anchored()
            .position(position)
            .offset(point(px(2.), px(2.)))
            .snap_to_window_with_margin(px(8.))
            .child(menu)
            .into_any_element()
    }
    pub(super) fn delete_server_dialog(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let p = self.ui.palette();
        let server = &self.config.favorites[index];
        let name = if server.name.is_empty() {
            server.host.clone()
        } else {
            server.name.clone()
        };
        let logo = if let Some(os) = server.os_pretty_name.as_deref().filter(|s| !s.is_empty()) {
            os_icon(os, 28.).into_any_element()
        } else {
            icon("server", 28.)
                .text_color(rgb(p.muted))
                .into_any_element()
        };
        let panel = self
            .surface()
            .flex()
            .flex_col()
            .gap(px(16.))
            .bg(rgb(p.background))
            .p(px(24.))
            .pt(px(20.))
            .rounded(px(12.))
            .w(px(400.))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx)))
            .child(
                row()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(self.font() * 1.2))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.t("modals.deleteServerTitle")),
                    )
                    .child(
                        self.icon_button("close-delete", "x", 18.)
                            .text_color(rgb(p.muted))
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx))),
                    ),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .text_size(px(self.font() * 0.95))
                    .child(self.t("modals.deleteServerConfirm")),
            )
            .child(
                self.surface()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(16.))
                    .py(px(12.))
                    .bg(rgb(p.hover))
                    .child(logo)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_color(rgb(p.muted))
                                    .text_size(px(self.font() * 0.8))
                                    .child(format!("SSH {}", server.user)),
                            ),
                    ),
            )
            .when_some(self.home_state.notice, |d, key| {
                d.child(div().text_color(rgb(0xef4444)).child(self.t(key)))
            })
            .child(
                row()
                    .justify_end()
                    .gap(px(10.))
                    .child(
                        self.button("cancel-delete", self.t("common.cancel"), false)
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx))),
                    )
                    .child(
                        Self::button_with_colors(
                            "delete-favorite",
                            self.t("common.delete"),
                            rgb(0xef4444),
                            rgb(0xffffff),
                            rgb(0xdc2626).into(),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.edit_catalog(
                                |config| {
                                    config.favorites.remove(index);
                                },
                                cx,
                            ) {
                                this.dismiss_overlay(cx);
                            }
                        })),
                    ),
            );
        center()
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .bg(rgba(0x00000080))
            .child(panel)
            .into_any_element()
    }

    fn open_server_for_mcp(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(section) = self
            .ui
            .sections
            .iter()
            .position(|section| section.id == "mcp")
        else {
            return;
        };
        if self.config.favorites[index].id.is_none()
            && !self.edit_catalog(
                |config| {
                    config.favorites[index].id = Some(yassh_gpui::paths::new_uuid());
                },
                cx,
            )
        {
            return;
        }
        let server = &self.config.favorites[index];
        let id = server.id.clone().unwrap();
        let name = if server.name.is_empty() {
            &server.host
        } else {
            &server.name
        };
        let allowed = self.config.mcp_allowed_server_ids.contains(&id);
        self.settings_page = section;
        self.page = Page::Settings(section);
        if !allowed {
            let answers = [
                PromptButton::ok(self.t("mcp.grantAccess")),
                PromptButton::cancel(self.t("common.cancel")),
            ];
            let prompt = w.prompt(
                PromptLevel::Info,
                &self.t("mcp.openForMcp"),
                Some(name),
                &answers,
                cx,
            );
            cx.spawn(async move |view, cx| {
                if prompt.await == Ok(0) {
                    let _ = view.update(cx, |this, cx| {
                        if this
                            .config
                            .favorites
                            .iter()
                            .any(|server| server.id.as_ref() == Some(&id))
                        {
                            this.change_mcp_access(id, true, cx);
                        }
                    });
                }
            })
            .detach();
        }
    }
}
