use super::super::file_actions::permission_mode;
use super::*;
use gpui_component::{Sizable, spinner::Spinner};

impl Client {
    pub(crate) fn sftp_dialog_overlay(&self, cx: &Context<Self>) -> Option<Div> {
        let Page::Remote(tab) = self.page else {
            return None;
        };
        let remote = self.remotes.get(&tab)?;
        let dialog = remote.browser.dialog.as_ref()?;
        Some(remote.file_dialog(self, dialog, cx))
    }

    fn dismiss_sftp_dialog(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(remote) = self.remotes.get_mut(&tab) {
            remote.browser.dialog = None;
            remote.error = None;
            remote.focus_sftp_content(window, cx);
            cx.notify();
        }
    }
}

#[derive(Clone)]
enum MenuAction {
    Browse(String),
    Refresh,
    Copy(String),
    File(FileAction),
}

impl Remote {
    pub(super) fn file_menu(&self, c: &Client, menu: &Menu, cx: &Context<Client>) -> AnyElement {
        let tab = self.tab;
        let p = c.ui.palette();
        let parent = self.dir.path.clone();
        let mut items = Vec::new();
        if let Some(entry) = &menu.entry {
            let name = &entry.filename;
            let path = utils::normalize_remote_path(&format!("{parent}/{name}"));
            let folder = entry.target_attrs.unwrap_or(entry.attrs).mode & 0o170000 == 0o040000;
            let directory = entry.attrs.mode & 0o170000 == 0o040000;
            if folder {
                items.push((
                    "sftp.goto",
                    "mouse-pointer-2",
                    MenuAction::Browse(path.clone()),
                ));
            }
            items.extend([
                (
                    "sftp.rename",
                    "square-pen",
                    MenuAction::File(FileAction::Rename(name.clone())),
                ),
                ("sftp.copyPath", "copy", MenuAction::Copy(path)),
                (
                    "sftp.rights",
                    "shield",
                    MenuAction::File(FileAction::Permissions {
                        name: name.clone(),
                        mode: entry.target_attrs.unwrap_or(entry.attrs).mode,
                    }),
                ),
            ]);
            if (!folder || directory) && utils::validate_local_filename(name).is_ok() {
                items.push((
                    "sftp.download",
                    "download",
                    MenuAction::File(FileAction::Download {
                        name: name.clone(),
                        directory,
                    }),
                ));
            }
        }
        items.extend([
            (
                "sftp.newFolder",
                "box",
                MenuAction::File(FileAction::CreateDirectory),
            ),
            ("sftp.refresh", "refresh-cw", MenuAction::Refresh),
            ("sftp.copyDirPath", "copy", MenuAction::Copy(parent)),
        ]);
        if let Some(entry) = &menu.entry {
            items.push((
                "common.delete",
                "trash-2",
                MenuAction::File(FileAction::Delete {
                    name: entry.filename.clone(),
                    directory: entry.attrs.mode & 0o170000 == 0o040000,
                }),
            ));
        }
        let panel = c
            .surface()
            .occlude()
            .min_w(px(232.))
            .rounded(px(12.))
            .p(px(8.))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                this.remotes.get_mut(&tab).unwrap().browser.dismiss_menu();
                cx.notify();
            }))
            .children(items.into_iter().map(|(key, glyph, action)| {
                row()
                    .id(key)
                    .h(px(41.))
                    .px(px(15.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .text_size(px(c.font() - 1.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(key == "common.delete", |d| d.text_color(rgb(0xef4444)))
                    .child(icon(glyph, 14.))
                    .child(c.t(key))
                    .cursor_pointer()
                    .hover(move |d| d.bg(rgb(p.hover)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.remotes.get_mut(&tab).unwrap().browser.dismiss_menu();
                        match &action {
                            MenuAction::Browse(path) => this.browse(tab, path.clone(), w, cx),
                            MenuAction::Refresh => this.refresh_sftp(tab, w, cx),
                            MenuAction::Copy(path) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                            }
                            MenuAction::File(action) => {
                                this.start_file_action(tab, action.clone(), w, cx)
                            }
                        }
                        cx.notify();
                    }))
            }));
        deferred(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        )
        .into_any_element()
    }

    pub(super) fn file_dialog(&self, c: &Client, dialog: &FileDialog, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let tab = self.tab;
        let saving = self.pending.is_some();
        let (title, width, button, content) = match dialog {
            FileDialog::Edit { action, input } => match action {
                FileAction::Permissions { name, .. } => (
                    c.t("sftp.chmodTitle"),
                    500.,
                    c.button("save-sftp-dialog", c.t("common.save"), true),
                    self.permissions(c, name, input, cx),
                ),
                FileAction::Rename(_) => (
                    c.t("sftp.renameTitle"),
                    400.,
                    c.button("save-sftp-dialog", c.t("common.save"), true),
                    div().child(c.text_input(input, 12.).disabled(saving)),
                ),
                _ => (
                    c.t("sftp.newFolder"),
                    400.,
                    c.button("save-sftp-dialog", c.t("sftp.create"), true),
                    div().child(c.text_input(input, 12.).disabled(saving)),
                ),
            },
            FileDialog::Delete {
                name, directory, ..
            } => (
                c.t(if *directory {
                    "sftp.deleteFolderConfirm"
                } else {
                    "sftp.deleteConfirm"
                })
                .replace("{name}", name),
                400.,
                Client::button_with_colors(
                    "confirm-sftp-delete",
                    row()
                        .gap(px(8.))
                        .when(saving, |d| {
                            d.child(
                                Spinner::new()
                                    .icon(icon("loader-circle", 16.))
                                    .with_size(px(16.))
                                    .color(rgb(0xffffff).into()),
                            )
                        })
                        .child(c.t("common.delete")),
                    rgb(0xef4444),
                    rgb(0xffffff),
                    rgb(0xdc2626).into(),
                ),
                div().px(px(10.)).py(px(6.)).child(name.clone()),
            ),
        };
        let delete_focus = match dialog {
            FileDialog::Delete { focus, .. } => Some(focus),
            FileDialog::Edit { .. } => None,
        };
        let deleting = delete_focus.is_some();
        let dismiss = cx.listener(move |this, _, w, cx| this.dismiss_sftp_dialog(tab, w, cx));
        center()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .when_some(delete_focus, |d, focus| d.track_focus(focus))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.dismiss_sftp_dialog(tab, w, cx);
                }
            }))
            .child(
                c.surface()
                    .flex()
                    .flex_col()
                    .w(px(width))
                    .max_w(relative(0.94))
                    .max_h(relative(0.94))
                    .rounded(px(12.))
                    .bg(rgb(p.background))
                    .shadow_lg()
                    .child(
                        row()
                            .min_h(px(70.))
                            .px(px(25.))
                            .py(px(12.))
                            .gap(px(12.))
                            .flex_none()
                            .justify_between()
                            .border_b_1()
                            .border_color(rgba(p.border))
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(c.font() * 1.1))
                            .child(div().flex_1().min_w_0().child(title))
                            .child(
                                c.icon_button("close-sftp-dialog", "x", 20.)
                                    .text_color(rgb(p.muted))
                                    .hover(move |d| d.bg(rgb(p.hover)))
                                    .on_click(dismiss),
                            ),
                    )
                    .child(
                        column()
                            .id("sftp-dialog-body")
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p(px(25.))
                            .gap(px(10.))
                            .child(content)
                            .when_some(self.error.as_ref(), |d, error| {
                                d.child(div().text_color(rgb(0xef4444)).child(c.t(error)))
                            })
                            .child(
                                row().mt(px(20.)).justify_end().child(
                                    button
                                        .h(px(41.))
                                        .px(px(20.))
                                        .when(saving, |d| {
                                            d.opacity(if deleting { 0.8 } else { 0.5 })
                                                .cursor_default()
                                        })
                                        .when(!saving, |d| {
                                            d.on_click(cx.listener(move |this, _, w, cx| {
                                                if deleting {
                                                    this.confirm_file_delete(tab, w, cx);
                                                } else {
                                                    this.submit_file_dialog(tab, w, cx);
                                                }
                                            }))
                                        }),
                                ),
                            ),
                    ),
            )
    }

    fn permissions(
        &self,
        c: &Client,
        name: &str,
        input: &Entity<InputState>,
        cx: &Context<Client>,
    ) -> Div {
        let p = c.ui.palette();
        let saving = self.pending.is_some();
        let mode = permission_mode(&input.read(cx).value()).unwrap_or_default();
        let permissions = ["sftp.read", "sftp.write", "sftp.execute"];
        let permission_cell = || center().w(relative(0.2)).min_w_0();
        let permission_row = || row().border_b_1().border_color(rgba(p.border));
        let mut table = column().child(
            permission_row()
                .h(px(36.))
                .font_weight(FontWeight::BOLD)
                .child(div().flex_1().child(c.t("sftp.rights")))
                .children(
                    permissions
                        .map(|key| permission_cell().child(div().truncate().child(c.t(key)))),
                ),
        );
        for (role, shift) in [("sftp.owner", 6), ("sftp.group", 3), ("sftp.others", 0)] {
            table = table.child(
                permission_row()
                    .h(px(47.))
                    .child(div().flex_1().child(c.t(role)))
                    .children([4, 2, 1].into_iter().map(|flag| {
                        let mask = flag << shift;
                        let checked = mode & mask != 0;
                        let input = input.clone();
                        permission_cell().child(
                            row()
                                .id(("sftp-permission", mask as usize))
                                .w(px(44.))
                                .h(px(22.))
                                .child(PermissionSwitch {
                                    checked,
                                    track: p.hover,
                                    accent: p.accent,
                                })
                                .when(!saving, |d| {
                                    d.cursor_pointer().on_click(cx.listener(move |_, _, w, cx| {
                                        input.update(cx, |input, cx| {
                                            let mode =
                                                permission_mode(&input.value()).unwrap_or_default();
                                            input.set_value(format!("{:03o}", mode ^ mask), w, cx);
                                        });
                                        cx.notify();
                                    }))
                                }),
                        )
                    })),
            );
        }
        column()
            .gap(px(18.))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .child(name.to_owned()),
            )
            .child(table)
            .child(
                row()
                    .gap(px(10.))
                    .child(format!("{}:", c.t("sftp.mode")))
                    .child(
                        div()
                            .w(px(62.))
                            .child(c.text_input(input, 6.).disabled(saving)),
                    ),
            )
    }

    pub(super) fn transfer_panel(&self, c: &Client, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let p = c.ui.palette();
        let transfers = &self.browser.transfers;
        let active = transfers
            .iter()
            .filter(|task| task.status == TransferStatus::Active)
            .count();
        column()
            .w(px(350.))
            .max_w(relative(0.30))
            .flex_none()
            .min_h_0()
            .border_l_1()
            .border_color(rgba(p.border))
            .child(
                row()
                    .h(TOOLBAR_HEIGHT)
                    .px(px(15.))
                    .gap(px(8.))
                    .flex_none()
                    .border_b_1()
                    .border_color(rgba(p.border))
                    .child(icon("cloud-upload", 16.).text_color(rgb(p.accent)))
                    .child(
                        div()
                            .truncate()
                            .flex_1()
                            .font_weight(FontWeight::BOLD)
                            .child(format!("{} ({active})", c.t("sftp.tasks"))),
                    )
                    .when(active < transfers.len(), |d| {
                        d.child(
                            c.button("clear-sftp-tasks", c.t("sftp.clear"), false)
                                .h(px(26.))
                                .px(px(8.))
                                .text_size(px(c.font() - 3.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remotes
                                        .get_mut(&tab)
                                        .unwrap()
                                        .browser
                                        .transfers
                                        .retain(|task| task.status == TransferStatus::Active);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(transfers.is_empty(), |d| {
                d.child(
                    center()
                        .flex_1()
                        .text_color(rgb(p.muted))
                        .child(c.t("sftp.transferEmpty")),
                )
            })
            .when(!transfers.is_empty(), |d| {
                d.child(
                    column()
                        .id(("sftp-tasks", tab))
                        .flex_1()
                        .min_h_0()
                        .p(px(15.))
                        .gap(px(8.))
                        .overflow_y_scrollbar()
                        .children(transfers.iter().rev().map(|task| {
                            let (status, color) = match task.status {
                                TransferStatus::Active => (
                                    if task.upload {
                                        "sftp.uploading"
                                    } else {
                                        "sftp.downloading"
                                    },
                                    p.accent,
                                ),
                                TransferStatus::Done => ("common.success", p.muted),
                                TransferStatus::Failed => ("common.error", 0xef4444),
                            };
                            c.surface()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(10.))
                                .p(px(10.))
                                .child(
                                    icon(if task.upload { "upload" } else { "download" }, 16.)
                                        .text_color(rgb(color)),
                                )
                                .child(
                                    column()
                                        .min_w_0()
                                        .flex_1()
                                        .child(div().truncate().child(task.label.clone()))
                                        .child(
                                            div()
                                                .text_size(px(c.font() - 2.))
                                                .text_color(rgb(color))
                                                .child(c.t(status)),
                                        ),
                                )
                        })),
                )
            })
    }
}

#[derive(IntoElement)]
struct PermissionSwitch {
    checked: bool,
    track: u32,
    accent: u32,
}

impl RenderOnce for PermissionSwitch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let progress = gpui_base::transition(
            "sftp-permission-switch",
            if self.checked { 1. } else { 0. },
            gpui_base::Transition::new(Duration::from_millis(200)),
            window,
            cx,
        );
        row()
            .size_full()
            .rounded_full()
            .px(px(3.))
            .bg(Hsla::from(rgb(self.track)).blend(Hsla::from(rgb(self.accent)).opacity(progress)))
            .child(
                div()
                    .ml(px(22. * progress))
                    .size(px(16.))
                    .rounded_full()
                    .bg(rgb(0xffffff)),
            )
    }
}
