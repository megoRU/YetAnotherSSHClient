use super::*;

impl Client {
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
            let enabled = !matches!(label, "mcp.openForMcp" | "forward.title");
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
            menu = menu.child(if enabled {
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
                            "common.duplicate" => {
                                let server = &this.config.favorites[index];
                                let name = if server.name.is_empty() {
                                    &server.host
                                } else {
                                    &server.name
                                };
                                // У копии нет доверенного отпечатка и привязки к вольту.
                                let copy = config::SshConfig {
                                    name: format!("{name} - {}", this.t("common.copySuffix")),
                                    host: server.host.clone(),
                                    port: server.port,
                                    user: server.user.clone(),
                                    os_pretty_name: server.os_pretty_name.clone(),
                                    category_id: server.category_id.clone(),
                                    sftp_default_directory: server.sftp_default_directory.clone(),
                                    auth_type: server.auth_type.clone(),
                                    ..Default::default()
                                };
                                this.config.favorites.push(copy);
                            }
                            "common.delete" => this.home_state.deleting_server = Some(index),
                            _ => {}
                        }
                        cx.notify();
                    }))
            } else {
                item.opacity(0.5)
            });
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
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .text_size(px(self.font() - 2.))
                    .child(self.t("gpui.preview")),
            )
            .child(
                row().justify_end().child(
                    self.button("delete-favorite", self.t("common.delete"), true)
                        .bg(rgb(0xef4444))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.config.favorites.remove(index);
                            this.dismiss_overlay(cx);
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
