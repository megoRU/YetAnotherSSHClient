use super::*;

impl Client {
    pub(super) fn forward_tab_menu(
        &self,
        tab: usize,
        position: Point<Pixels>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let remote_actions;
        let (server, auth, actions): (_, _, &[_]) = if let Some(s3) = self.s3_tabs.get(&tab) {
            let profile = s3.saved_profile()?;
            let saved = self.config.favorites.iter().find(|f| f.id == profile.id && f.s3.is_some())?;
            (saved.clone(), None, &[("mcp.openForMcp", "file-text"), ("common.edit", "pen")])
        } else if let Some(mcp) = self.mcp_tabs.get(&tab).filter(|m| m.server.s3.is_some()) {
            (mcp.server.clone(), None, &[("common.connect", "box"), ("common.edit", "pen")])
        } else if let Some(mcp) = self.mcp_tabs.get(&tab) {
            (
                mcp.server.clone(),
                None,
                &[
                    ("sftp.connectSsh", "terminal"),
                    ("sftp.openSftp", "folder"),
                    ("common.edit", "pen"),
                ],
            )
        } else if let Some(forward) = self.forwards.get(&tab) {
            (
                forward.server().clone(),
                None,
                &[
                    ("sftp.openSftp", "folder"),
                    ("mcp.openForMcp", "file-text"),
                    ("common.edit", "pen"),
                ],
            )
        } else {
            let remote = self.remotes.get(&tab)?;
            let (server, auth) = remote.forwarding_profile(cx)?;
            let open_other = if remote.is_sftp_tab() {
                ("sftp.connectSsh", "terminal")
            } else {
                ("sftp.openSftp", "folder")
            };
            let monitoring = if self.ssh_monitoring_enabled(tab) {
                "terminal.disableMonitoring"
            } else {
                "terminal.enableMonitoring"
            };
            remote_actions = [
                open_other,
                ("mcp.openForMcp", "file-text"),
                (monitoring, "activity"),
                ("forward.title", "share-2"),
                ("common.edit", "pen"),
                ("common.duplicateConnection", "copy"),
            ];
            (server, Some(auth), &remote_actions)
        };
        let hover = self.ui.palette().hover;
        let mut menu = self
            .surface()
            .occlude()
            .min_w(px(200.))
            .rounded(px(12.))
            .p(px(6.))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.home_state.forward_tab_menu = None;
                cx.notify();
            }));
        for &(label, glyph) in actions {
            let server = server.clone();
            let auth = auth.clone();
            menu = menu.child(
                row()
                    .id(label)
                    .px(px(16.))
                    .py(px(10.))
                    .gap(px(10.))
                    .mb(px(2.))
                    .rounded(px(8.))
                    .text_size(px(self.small_font(1.)))
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(glyph, 14.))
                    .child(self.t(label))
                    .cursor_pointer()
                    .hover(move |d| d.bg(rgb(hover)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.home_state.forward_tab_menu = None;
                        match label {
                            "forward.title" => {
                                if let Some(auth) = &auth {
                                    this.open_forward_for(server.clone(), auth.clone(), w, cx);
                                }
                            }
                            "mcp.openForMcp" => this.open_mcp_tab(server.clone(), cx),
                            "terminal.enableMonitoring" | "terminal.disableMonitoring" => {
                                this.toggle_ssh_monitoring(tab, cx);
                            }
                            "common.connect" => this.open_s3(Some(server.clone()), false, w, cx),
                            "common.edit" if server.s3.is_some() => this.open_s3(Some(server.clone()), true, w, cx),
                            "common.edit" => this.edit_connection(server.clone(), w, cx),
                            "common.duplicateConnection" => {
                                if let Some(remote) = this.remotes.get(&tab) {
                                    this.open_remote_profile(
                                        Some(server.clone()),
                                        remote.is_sftp_tab(),
                                        w,
                                        cx,
                                    );
                                }
                            }
                            "sftp.connectSsh" | "sftp.openSftp" => this.open_remote_profile(
                                Some(server.clone()),
                                label == "sftp.openSftp",
                                w,
                                cx,
                            ),
                            _ => {}
                        }
                    })),
            );
        }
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
            .min_w(px(216.))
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
            if self.config.favorites[index].s3.is_some()
                && matches!(label, "sftp.openSftp" | "forward.title")
            {
                continue;
            }
            let item = row()
                .id(label)
                .px(px(16.))
                .py(px(11.))
                .gap(px(10.))
                .mb(px(2.))
                .rounded(px(8.))
                .text_size(px(self.font()))
                .font_weight(FontWeight::MEDIUM)
                .when(label == "common.delete", |d| d.text_color(rgb(0xef4444)))
                .child(icon(glyph, 16.))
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
                            "mcp.openForMcp" => {
                                this.open_mcp_tab(this.config.favorites[index].clone(), cx)
                            }
                            "forward.title" => this.open_forward(index, w, cx),
                            "common.duplicate" => this.duplicate_favorite(index, cx),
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
        let s3 = server.s3.as_ref();
        let details = if let Some(storage) = s3 {
            if storage.bucket.is_empty() {
                format!("S3 · {}", server.host)
            } else {
                format!("S3 · {} / {}", server.host, storage.bucket)
            }
        } else {
            format!("SSH {}", server.user)
        };
        let logo = if s3.is_some() {
            icon("box", 28.).text_color(rgb(p.accent)).into_any_element()
        } else if let Some(os) = server.os_pretty_name.as_deref().filter(|s| !s.is_empty()) {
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
                            .child(self.t(if s3.is_some() { "s3.deleteProfileTitle" } else { "modals.deleteServerTitle" })),
                    )
                    .child(
                        self.icon_button("close-delete", "x", 18., self.t("common.close"))
                            .text_color(rgb(p.muted))
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_overlay(cx))),
                    ),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .text_size(px((self.font() * 0.95).max(10.)))
                    .child(self.t(if s3.is_some() { "s3.deleteProfileHint" } else { "modals.deleteServerConfirm" })),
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
                                    .text_size(px((self.font() * 0.8).max(10.)))
                                    .truncate().child(details),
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
}
