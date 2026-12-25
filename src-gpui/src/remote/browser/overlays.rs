use super::super::file_actions::permission_mode;
use super::*;
use gpui_base::{Checkbox, CheckboxState};
use gpui_component::{Sizable, spinner::Spinner, tooltip::Tooltip};

impl Client {
    pub(crate) fn file_dialog_overlay(&self, cx: &Context<Self>) -> Option<Div> {
        let Page::Remote(tab) = self.page else {
            return None;
        };
        if let Some(state) = self.s3_tabs.get(&tab) {
            return Some(self.upload_dialog(tab, state.overwrite.as_ref()?, cx));
        }
        let remote = self.remotes.get(&tab)?;
        let dialog = remote.browser.dialog.as_ref()?;
        Some(remote.file_dialog(self, dialog, cx))
    }

    fn dismiss_file_dialog(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.s3_tabs.get_mut(&tab) {
            state.overwrite = None;
            window.blur(cx);
            cx.notify();
            return;
        }
        if let Some(remote) = self.remotes.get_mut(&tab) {
            remote.browser.dialog = None;
            remote.error = None;
            remote.focus_sftp_content(window, cx);
            cx.notify();
        }
    }

    fn replace_uploads(
        &mut self,
        tab: usize,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.s3_tabs.get_mut(&tab) {
            if let Some(prompt) = state.overwrite.take() {
                prompt.submit(all);
                self.dismiss_file_dialog(tab, window, cx);
            }
            return;
        }
        let Some(remote) = self.remotes.get_mut(&tab) else {
            return;
        };
        match remote.browser.dialog.take() {
            Some(FileDialog::Overwrite(prompt)) => prompt.submit(all),
            Some(FileDialog::Updates { entries, .. }) => {
                let files = entries
                    .into_iter()
                    .filter(|entry| all || entry.selected)
                    .map(|entry| entry.file)
                    .collect();
                self.upload_editor_changes(tab, files, window, cx);
            }
            other => {
                remote.browser.dialog = other;
                return;
            }
        }
        self.dismiss_file_dialog(tab, window, cx);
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
        let mut deletions = Vec::new();
        if let Some(entry) = &menu.entry {
            let selected = &self.browser.selected;
            if selected.len() > 1 {
                let listing = self.listing(c);
                deletions = listing.selected_deletions(selected);
                let mut downloads = Vec::new();
                for row in &listing.rows {
                    let file = &listing.entries[row.entry];
                    if !row.valid || !selected.contains(&file.filename) {
                        continue;
                    }
                    let directory = file.attrs.mode & 0o170000 == 0o040000;
                    if (!row.folder || directory)
                        && utils::validate_local_filename(&file.filename).is_ok()
                    {
                        downloads.push((file.filename.clone(), directory));
                    }
                }
                if !downloads.is_empty() {
                    items.push((
                        "sftp.download",
                        "download",
                        MenuAction::File(FileAction::DownloadSelected(downloads)),
                    ));
                }
            } else {
                let name = &entry.filename;
                let path = utils::normalize_remote_path(&format!("{parent}/{name}"));
                let folder = entry.target_attrs.unwrap_or(entry.attrs).mode & 0o170000 == 0o040000;
                let directory = entry.attrs.mode & 0o170000 == 0o040000;
                deletions.push((name.clone(), directory));
                if folder {
                    items.push((
                        "sftp.goto",
                        "mouse-pointer-2",
                        MenuAction::Browse(path.clone()),
                    ));
                } else {
                    items.extend([
                        (
                            "sftp.open",
                            "mouse-pointer-2",
                            MenuAction::File(FileAction::Open(name.clone())),
                        ),
                        (
                            "sftp.openWith",
                            "mouse-pointer-2",
                            MenuAction::File(FileAction::OpenWith(name.clone())),
                        ),
                    ]);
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
        if !deletions.is_empty() {
            items.push((
                "common.delete",
                "trash-2",
                MenuAction::File(FileAction::Delete(deletions)),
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
                    .hover(move |d| {
                        if key == "common.delete" {
                            d.bg(Hsla::from(rgb(p.surface)).blend(rgba(0xef444426).into()))
                        } else {
                            d.bg(rgb(p.hover))
                        }
                    })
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
            FileDialog::Delete { entries, .. } => (
                if let [(name, _, directory)] = entries.as_slice() {
                    c.t(if *directory {
                        "sftp.deleteFolderConfirm"
                    } else {
                        "sftp.deleteConfirm"
                    })
                    .replace("{name}", name)
                } else {
                    c.t("common.delete")
                },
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
                column()
                    .pl(px(10.))
                    .pr(px(10.) + Scrollbar::width())
                    .py(px(6.))
                    .children(entries.iter().map(|(name, _, _)| {
                        div()
                            .py(px(3.))
                            .text_size(px(c.font() * 1.1))
                            .whitespace_normal()
                            .child(name.clone())
                    })),
            ),
            FileDialog::Overwrite(prompt) => return c.upload_dialog(tab, prompt, cx),
            FileDialog::Updates { entries, focus } => {
                let choices = entries
                    .iter()
                    .map(|e| (e.file.remote.as_str(), e.selected))
                    .collect();
                return c.overwrite_dialog(tab, choices, false, true, focus, cx);
            }
            FileDialog::Application {
                name,
                application,
                remember,
                focus,
            } => {
                return self.application_dialog(c, name, application, *remember, focus, cx);
            }
        };
        let delete_focus = match dialog {
            FileDialog::Delete { focus, .. } => Some(focus),
            _ => None,
        };
        let deleting = delete_focus.is_some();
        let footer = row()
            .flex_none()
            .justify_end()
            .when(deleting, |d| d.pt(px(30.)).pb(px(25.)).px(px(25.)))
            .when(!deleting, |d| d.mt(px(20.)))
            .child(
                button
                    .h(px(41.))
                    .px(px(20.))
                    .when(deleting, |d| d.min_w(px(100.)))
                    .when(saving, |d| {
                        d.opacity(if deleting { 0.8 } else { 0.5 }).cursor_default()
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
            );
        let body = column()
            .id("sftp-dialog-body")
            .min_h_0()
            .when(deleting, |d| d.max_h(px(150.)))
            .overflow_y_scrollbar()
            .id(("sftp-dialog-scroll", tab))
            .when(!deleting, |d| d.p(px(25.)))
            .gap(px(10.))
            .child(content)
            .when_some(self.error.as_ref(), |d, error| {
                d.child(div().text_color(rgb(0xef4444)).child(c.t(error)))
            });
        let (body, footer) = if deleting {
            (
                column()
                    .min_h_0()
                    .px(px(25.))
                    .pt(px(25.))
                    .child(body)
                    .into_any_element(),
                Some(footer),
            )
        } else {
            (body.child(footer).into_any_element(), None)
        };
        c.file_dialog_backdrop(tab, delete_focus, cx).child(
            c.file_dialog_surface(width)
                .child(c.file_dialog_header(tab, div().child(title), deleting, cx))
                .child(body)
                .children(footer),
        )
    }

    fn application_dialog(
        &self,
        c: &Client,
        name: &str,
        application: &str,
        remember: Option<bool>,
        focus: &FocusHandle,
        cx: &Context<Client>,
    ) -> Div {
        let tab = self.tab;
        let extension = utils::normalized_extension(name);
        let (title, message, cancel, confirm) = if remember.is_some() {
            let app = std::path::Path::new(application)
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or(application);
            (
                "sftp.openWith",
                c.t("sftp.openWithSelectedApplication")
                    .replace("{app}", app),
                "common.cancel",
                "sftp.open",
            )
        } else {
            (
                "sftp.fileAssociationUnavailableTitle",
                c.t("sftp.fileAssociationUnavailableMessage")
                    .replace("{extension}", &extension)
                    .replace("{applicationPath}", application),
                "common.no",
                "common.yes",
            )
        };
        let body = column()
            .p(px(25.))
            .gap(px(16.))
            .child(div().whitespace_normal().child(message))
            .when_some(remember, |d, checked| {
                d.child(
                    row()
                        .gap(px(16.))
                        .justify_between()
                        .child(
                            div().flex_1().min_w_0().whitespace_normal().child(
                                c.t("sftp.alwaysUseAppForExtension")
                                    .replace("{extension}", &extension),
                            ),
                        )
                        .child(
                            c.switch(checked)
                                .id("remember-sftp-editor")
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(FileDialog::Application {
                                        remember: Some(value),
                                        ..
                                    }) = &mut this.remotes.get_mut(&tab).unwrap().browser.dialog
                                    {
                                        *value = !*value;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
            .child(
                row()
                    .justify_end()
                    .gap(px(12.))
                    .mt(px(8.))
                    .child(c.button("cancel-sftp-editor", c.t(cancel), false).on_click(
                        cx.listener(move |this, _, w, cx| {
                            if let Some(FileDialog::Application {
                                remember: None,
                                application,
                                ..
                            }) = &this.remotes[&tab].browser.dialog
                                && this.config.file_associations.get(&extension)
                                    == Some(application)
                            {
                                this.config.file_associations.remove(&extension);
                                this.save_preferences(cx);
                            }
                            this.dismiss_file_dialog(tab, w, cx);
                        }),
                    ))
                    .child(
                        c.button("open-sftp-editor", c.t(confirm), true)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                let Some(FileDialog::Application {
                                    name,
                                    application,
                                    remember,
                                    ..
                                }) = this.remotes.get_mut(&tab).unwrap().browser.dialog.take()
                                else {
                                    return;
                                };
                                this.dismiss_file_dialog(tab, w, cx);
                                if let Some(remember) = remember {
                                    this.open_sftp_file(
                                        tab,
                                        name,
                                        Some(application),
                                        remember,
                                        w,
                                        cx,
                                    );
                                } else {
                                    this.pick_sftp_application(tab, name, w, cx);
                                }
                            })),
                    ),
            );
        c.file_dialog_backdrop(tab, Some(focus), cx).child(
            c.file_dialog_surface(500.)
                .child(c.file_dialog_header(tab, div().child(c.t(title)), true, cx))
                .child(body),
        )
    }
}

impl Client {
    fn upload_dialog(&self, tab: usize, prompt: &OverwritePrompt, cx: &Context<Self>) -> Div {
        let folder = prompt.entries.len() == 1 && prompt.entries[0].directory;
        let choices = prompt
            .entries
            .iter()
            .map(|e| (e.path.as_str(), e.selected))
            .collect();
        self.overwrite_dialog(tab, choices, folder, false, &prompt.focus, cx)
    }

    fn overwrite_selection(&mut self, tab: usize, index: usize) -> Option<&mut bool> {
        let prompt = if let Some(state) = self.s3_tabs.get_mut(&tab) {
            state.overwrite.as_mut()?
        } else {
            match self.remotes.get_mut(&tab)?.browser.dialog.as_mut()? {
                FileDialog::Overwrite(prompt) => prompt,
                FileDialog::Updates { entries, .. } => {
                    return Some(&mut entries.get_mut(index)?.selected);
                }
                _ => return None,
            }
        };
        Some(&mut prompt.entries.get_mut(index)?.selected)
    }

    fn overwrite_dialog(
        &self,
        tab: usize,
        entries: Vec<(&str, bool)>,
        single_folder: bool,
        updates: bool,
        focus: &FocusHandle,
        cx: &Context<Client>,
    ) -> Div {
        let c = self;
        let p = c.ui.palette();
        let single = entries.len() == 1;
        let can_replace = entries.iter().any(|(_, selected)| *selected);
        let title = c.t(if updates {
            "sftp.fileUpdateTitle"
        } else if single_folder {
            "sftp.overwriteTitleDir"
        } else {
            "sftp.overwriteTitle"
        });
        let message = if updates {
            c.t("sftp.fileUpdateConfirm")
                .replace("{name}", &entries.len().to_string())
        } else if single {
            let name = if self.s3_tabs.contains_key(&tab) {
                entries[0].0
            } else {
                entries[0].0.rsplit('/').next().unwrap_or(entries[0].0)
            };
            c.t(if single_folder {
                "sftp.overwriteConfirmDir"
            } else {
                "sftp.overwriteConfirm"
            })
            .replace("{name}", name)
        } else {
            c.t("sftp.overwriteMultiConfirm")
        };
        let body = column()
            .min_h_0()
            .px(px(25.))
            .pt(px(25.))
            .gap(px(14.))
            .child(
                div()
                    .whitespace_normal()
                    .text_size(px(c.font() * 1.05))
                    .child(message),
            )
            .when(!single || updates, |d| {
                d.child(
                    c.surface().bg(rgb(p.background)).min_h_0().child(
                        column()
                            .id("overwrite-conflicts")
                            .max_h(px(240.))
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p(px(8.))
                            .pr(px(8.) + Scrollbar::width())
                            .gap(px(6.))
                            .children(entries.into_iter().enumerate().map(
                                |(index, (path, selected))| {
                                    let owner = cx.entity();
                                    Checkbox::new(("overwrite-entry", index))
                                        .checked(selected)
                                        .accessibility_label(path.to_owned())
                                        .flex()
                                        .items_center()
                                        .min_h(px(27.))
                                        .gap(px(10.))
                                        .font_weight(FontWeight::BOLD)
                                        .cursor_pointer()
                                        .child(
                                            center()
                                                .size(px(18.))
                                                .rounded(px(5.))
                                                .border_2()
                                                .border_color(rgb(p.muted))
                                                .when(selected, |d| {
                                                    d.bg(rgb(p.accent))
                                                        .border_color(rgb(p.accent))
                                                        .child(
                                                            icon("check", 13.)
                                                                .text_color(rgb(0xffffff)),
                                                        )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .whitespace_normal()
                                                .child(path.to_owned()),
                                        )
                                        .on_change(move |state, _, _, cx| {
                                            owner.update(cx, |this, cx| {
                                                let selected = this.overwrite_selection(tab, index);
                                                if let Some(selected) = selected {
                                                    *selected = state == CheckboxState::Checked;
                                                    cx.notify();
                                                }
                                            });
                                        })
                                },
                            )),
                    ),
                )
            });
        let button = |id, key, primary| {
            c.button(id, c.t(key), primary)
                .h(px(41.))
                .px(px(20.))
                .whitespace_nowrap()
        };
        let dismiss_button = |id, key| {
            button(id, key, false).on_click(cx.listener(move |this, _, w, cx| {
                this.dismiss_file_dialog(tab, w, cx);
            }))
        };
        let footer = row()
            .flex_none()
            .flex_wrap()
            .justify_end()
            .gap(px(12.))
            .px(px(25.))
            .pt(px(30.))
            .pb(px(25.))
            .child(dismiss_button("overwrite-cancel", "common.cancel"))
            .when(!updates, |d| {
                d.child(dismiss_button("overwrite-skip", "sftp.skip"))
            })
            .when(!single, |d| {
                d.child(button("overwrite-all", "sftp.replaceAll", false).on_click(
                    cx.listener(move |this, _, w, cx| this.replace_uploads(tab, true, w, cx)),
                ))
            })
            .child(
                button(
                    "overwrite-selected",
                    if single {
                        "sftp.replace"
                    } else {
                        "sftp.replaceSelected"
                    },
                    true,
                )
                .when(!can_replace, |d| {
                    d.opacity(0.55)
                        .cursor_default()
                        .hover(move |d| d.bg(rgb(p.accent)))
                })
                .when(can_replace, |d| {
                    d.on_click(
                        cx.listener(move |this, _, w, cx| this.replace_uploads(tab, false, w, cx)),
                    )
                }),
            );
        c.file_dialog_backdrop(tab, Some(focus), cx).child(
            c.file_dialog_surface(680.)
                .child(
                    self.file_dialog_header(
                        tab,
                        row()
                            .gap(px(10.))
                            .child(icon("triangle-alert", 20.).text_color(rgb(0xef4444)))
                            .child(div().min_w_0().child(title)),
                        true,
                        cx,
                    ),
                )
                .child(body)
                .child(footer),
        )
    }

    fn file_dialog_backdrop(
        &self,
        tab: usize,
        focus: Option<&FocusHandle>,
        cx: &Context<Client>,
    ) -> Div {
        center()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .when_some(focus, |d, focus| d.track_focus(focus))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.dismiss_file_dialog(tab, w, cx);
                }
            }))
    }

    fn file_dialog_surface(&self, width: f32) -> Div {
        let c = self;
        c.surface()
            .flex()
            .flex_col()
            .min_w_0()
            .w(px(width))
            .max_w(relative(0.94))
            .max_h(relative(0.94))
            .rounded(px(12.))
            .bg(rgb(c.ui.palette().background))
            .shadow_lg()
    }

    fn file_dialog_header(
        &self,
        tab: usize,
        title: Div,
        confirmation: bool,
        cx: &Context<Client>,
    ) -> Div {
        let c = self;
        let p = c.ui.palette();
        let close = c.t("common.close");
        row()
            .min_h(px(70.))
            .px(px(25.))
            .py(px(if confirmation { 20. } else { 12. }))
            .gap(px(12.))
            .flex_none()
            .justify_between()
            .border_b_1()
            .border_color(rgba(p.border))
            .font_weight(FontWeight::BOLD)
            .text_size(px(c.font() * 1.1))
            .line_height(relative(1.4))
            .child(title.flex_1().min_w_0().whitespace_normal())
            .child(
                c.icon_button(
                    "close-sftp-dialog",
                    "x",
                    if confirmation { 18. } else { 20. },
                )
                .text_color(rgb(p.muted))
                .hover(move |d| d.bg(rgb(p.hover)))
                .when(confirmation, |d| {
                    d.hover(move |d| d.bg(rgb(p.hover)).text_color(rgb(p.text)))
                        .tooltip(move |w, cx| Tooltip::new(close.clone()).build(w, cx))
                })
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.dismiss_file_dialog(tab, w, cx);
                })),
            )
    }
}

impl Remote {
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
