use super::*;

impl Client {
    pub(super) fn keyword_colors(&self) -> Div {
        let mut list = column().mt(px(15.)).gap(px(10.)).max_w(px(220.));
        for (label, color) in &self.ui.keywords {
            list = list.child(
                row()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(self.small_font(1.)))
                            .opacity(0.9)
                            .child(label.clone()),
                    )
                    .child(div().w(px(40.)).h(px(18.)).rounded(px(4.)).bg(rgb(*color))),
            );
        }
        list
    }

    fn external(&self, label: String, url: &'static str, arrow: bool) -> Stateful<Div> {
        self.button(url, label, false)
            .px(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .when(arrow, |d| d.child(icon("external-link", 14.)))
            .on_click(move |_, _, cx| cx.open_url(url))
    }

    pub(super) fn action(&self, key: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let backup_disabled = self.config_error || self.backup_busy();
        let action = match key {
            "settings.programLicense" => self.external(
                self.t("settings.license"),
                "https://github.com/megoRU/YetAnotherSSHClient/blob/main/LICENSE",
                true,
            ),
            "settings.thirdPartyLicenses" => self.external(
                self.t("settings.thirdPartyLicensesOpen"),
                "https://github.com/megoRU/YetAnotherSSHClient/blob/main/THIRD_PARTY_LICENSES.md",
                true,
            ),
            "settings.otherProjects" => {
                self.external("megoru.ru".into(), "https://megoru.ru", true)
            }
            "settings.exportLogs" => self
                .button("export-logs", icon("download", 16.), false)
                .child(self.t(key))
                .on_click(cx.listener(|this, _, _, cx| this.export_logs(cx))),
            "settings.export" => self
                .button("export-config", icon("download", 16.), false)
                .child(self.t(key))
                .when(backup_disabled, |d| d.opacity(0.5).cursor_default())
                .when(!backup_disabled, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.export_config(cx)))
                }),
            "vault.regenerate" => self
                .button("regenerate-vault", icon("refresh-cw", 16.), false)
                .child(self.t(key))
                .when(backup_disabled, |d| d.opacity(0.5).cursor_default())
                .when(!backup_disabled, |d| {
                    d.on_click(cx.listener(|this, _, w, cx| this.confirm_regeneration(w, cx)))
                }),
            "settings.import" => self
                .button("import-config", icon("cloud-upload", 16.), false)
                .child(self.t(key))
                .when(backup_disabled, |d| d.opacity(0.5).cursor_default())
                .when(!backup_disabled, |d| {
                    d.on_click(cx.listener(|this, _, w, cx| this.import_backup(w, cx)))
                }),
            _ => return None,
        };
        Some(
            action
                .px(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .into_any_element(),
        )
    }

    fn export_config(&self, cx: &mut Context<Self>) {
        let Some(home) = yassh_gpui::paths::home_dir() else {
            return;
        };
        let prompt = cx.prompt_for_new_path_with_extension(
            &home,
            Some("minissh_config_backup.json"),
            "json",
        );
        let runtime = self.runtime.clone();
        let snapshot = self.config.clone();
        cx.spawn(async move |view, cx| {
            let mut path = match prompt.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = view.update(cx, |this, cx| {
                        this.notify_error("settings.export", "common.error", cx)
                    });
                    return;
                }
            };
            if !is_json_path(&path) {
                path.as_mut_os_string().push(".json");
                // The native picker only confirmed overwriting the original name.
                let target = path.clone();
                if cx
                    .background_executor()
                    .spawn(async move { target.exists() })
                    .await
                {
                    let Ok(confirm) = view.update(cx, |this, cx| {
                        this.confirm_notification(
                            "settings.export",
                            this.t("sftp.overwriteConfirm")
                                .replace("{name}", &path.to_string_lossy()),
                            "sftp.replace",
                            notifications::NotificationKind::Info,
                            cx,
                        )
                    }) else {
                        return;
                    };
                    if !confirm.await.unwrap_or(false) {
                        return;
                    }
                }
            }
            let result = runtime
                .spawn(async move {
                    let safe = yassh_gpui::backup_export::prepare_config_export(snapshot)
                        .await
                        .map_err(|e| e.localized())?;
                    let bytes = serde_json::to_vec_pretty(&safe)
                        .map_err(|_| "errors.invalidConfigFormat".to_string())?;
                    config::write_atomic_sync(&path, &bytes).map_err(|_| "common.error".to_string())
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => this.notify_success("settings.exportSuccess", cx),
                    Ok(Err(key)) => this.notify_error("settings.export", &key, cx),
                    Err(_) => this.notify_error("settings.export", "common.error", cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_logs(&mut self, cx: &mut Context<Self>) {
        let Some(home) = yassh_gpui::paths::home_dir() else {
            return;
        };
        let prompt = cx.prompt_for_new_path(&home, Some("yassh-logs.txt"));
        cx.spawn(async move |view, cx| {
            let result = match prompt.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor()
                        .spawn(async move {
                            let report = yassh_gpui::logger::export_text(env!("CARGO_PKG_VERSION"));
                            config::write_atomic_sync(&path, report.as_bytes()).is_ok()
                        })
                        .await
                }
                Ok(Ok(None)) => return,
                _ => false,
            };
            let _ = view.update(cx, |this, cx| {
                if result {
                    this.notify_success("settings.exportLogsSuccess", cx);
                } else {
                    this.notify_error("settings.exportLogs", "common.error", cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn tunnel_setup(&self) -> Div {
        let mut steps = row().my(px(12.)).gap(px(8.)).flex_wrap();
        for (i, (key, url)) in [
            (
                "openAiTunnel.createTunnel",
                "https://platform.openai.com/settings/organization/tunnels",
            ),
            (
                "openAiTunnel.createApiKey",
                "https://platform.openai.com/api-keys",
            ),
            ("openAiTunnel.addPlugin", "https://chatgpt.com/plugins"),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                steps = steps.child(icon("arrow-right", 16.));
            }
            steps = steps.child(self.external(self.t(key), url, false));
        }
        column()
            .text_color(rgb(self.ui.palette().muted))
            .child(steps)
            .child(
                div()
                    .text_size(px(self.small_font(1.)))
                    .child(self.t("openAiTunnel.setupCredentials")),
            )
            .child(
                div()
                    .text_size(px(self.small_font(1.)))
                    .child(self.t("openAiTunnel.chatGptAuth")),
            )
    }

    pub(super) fn tunnel(&self, cx: &Context<Self>) -> Div {
        let services = &self.services;
        let p = self.ui.palette();
        let label = |key| div().font_weight(FontWeight::SEMIBOLD).child(self.t(key));
        let hint = |key| {
            div()
                .text_color(rgb(p.muted))
                .text_size(px(self.small_font(1.)))
                .child(self.t(key))
        };
        let Some(status) = services.tunnel_status.as_ref() else {
            return div().py(px(18.)).child(hint(
                services
                    .tunnel_error
                    .as_deref()
                    .unwrap_or("openAiTunnel.loading"),
            ));
        };
        let busy = services.tunnel_busy;
        let can_enable = !status.tunnel_id.is_empty() && status.has_key;
        let draft_id = services.tunnel_id.read(cx).value();
        let draft_key = services.tunnel_key.read(cx).value();
        let can_save = !busy
            && (draft_id.trim() != status.tunnel_id || !draft_key.trim().is_empty())
            && (!services.replacing_key || !draft_key.trim().is_empty());
        let line = || {
            row()
                .gap(px(24.))
                .min_h(px(64.))
                .py(px(18.))
                .border_b_1()
                .border_color(rgba(p.border))
        };
        let details = |title, description| {
            column()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(label(title))
                .child(hint(description))
        };
        let phase = if can_enable {
            format!("openAiTunnel.{}", status.phase)
        } else {
            "openAiTunnel.saveCredentials".into()
        };
        let toggle = |id, value, auto_start| {
            let enabled = !busy && (can_enable || value);
            self.switch(value)
                .id(id)
                .when(!enabled, |d| d.opacity(0.55))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if auto_start {
                                this.save_tunnel(None, Some(!value), w, cx);
                            } else {
                                this.save_tunnel(Some(!value), None, w, cx);
                            }
                        }))
                })
        };
        let field = |key, state: &Entity<InputState>| {
            column().gap(px(4.)).child(label(key)).child(
                div()
                    .max_w(px(400.))
                    .child(self.text_input(state, 8.).disabled(busy)),
            )
        };
        let mut credentials = column()
            .py(px(18.))
            .gap(px(16.))
            .child(field("openAiTunnel.id", &services.tunnel_id));
        if status.has_key && !services.replacing_key {
            credentials = credentials.child(
                column().gap(px(4.)).child(label("openAiTunnel.key")).child(
                    row().child(
                        self.button("replace-tunnel-key", icon("key-round", 16.), false)
                            .child(self.t("openAiTunnel.replaceKey"))
                            .when(busy, |d| d.opacity(0.55).cursor_default())
                            .when(!busy, |d| {
                                d.on_click(cx.listener(|this, _, w, cx| {
                                    this.services.replacing_key = true;
                                    this.services
                                        .tunnel_key
                                        .update(cx, |input, cx| input.focus(w, cx));
                                    cx.notify();
                                }))
                            }),
                    ),
                ),
            );
        } else {
            credentials = credentials
                .child(field("openAiTunnel.key", &services.tunnel_key))
                .when(services.replacing_key, |d| {
                    d.child(
                        row().child(
                            self.button(
                                "cancel-replace-tunnel-key",
                                self.t("common.cancel"),
                                false,
                            )
                            .when(busy, |d| d.opacity(0.55).cursor_default())
                            .when(!busy, |d| {
                                d.on_click(cx.listener(|this, _, w, cx| {
                                    this.services.replacing_key = false;
                                    this.services
                                        .tunnel_key
                                        .update(cx, |input, cx| input.set_value("", w, cx));
                                    this.services.tunnel_save_error = None;
                                    cx.notify();
                                }))
                            }),
                        ),
                    )
                });
        }
        credentials = credentials.child(hint("openAiTunnel.access")).child(
            row().child(
                self.button("tunnel-save", icon("save", 16.), true)
                    .child(self.t("common.save"))
                    .when(!can_save, |d| d.opacity(0.55).cursor_default())
                    .when(can_save, |d| {
                        d.on_click(
                            cx.listener(|this, _, w, cx| this.save_tunnel(None, None, w, cx)),
                        )
                    }),
            ),
        );
        let mut log = column()
            .gap(px(16.))
            .py(px(18.))
            .child(label("openAiTunnel.log"));
        if status.log.is_empty() {
            log = log.gap(px(4.)).child(hint("openAiTunnel.emptyLog"));
        } else {
            let english = self.config.language == "en";
            let entries = column().children(status.log.iter().map(|entry| {
                let time = chrono::DateTime::from_timestamp_millis(entry.timestamp)
                    .map(|time| {
                        time.with_timezone(&chrono::Local)
                            .format(if english {
                                "%-m/%-d/%y, %-I:%M:%S %p"
                            } else {
                                "%d.%m.%Y, %H:%M:%S"
                            })
                            .to_string()
                    })
                    .unwrap_or_default();
                let mut message = self.t(&format!("openAiTunnel.{}", entry.event));
                if let Some(code) = entry.http_status {
                    message.push_str(&format!(" (HTTP {code})"));
                }
                row()
                    .items_baseline()
                    .flex_wrap()
                    .py(px(6.))
                    .gap_x(px(12.))
                    .gap_y(px(4.))
                    .child(div().text_color(rgb(p.muted)).child(time))
                    .child(div().min_w_0().max_w_full().child(message))
                    .children(entry.detail.as_ref().map(|detail| {
                        div()
                            .min_w_0()
                            .max_w_full()
                            .text_color(rgb(p.muted))
                            .child(detail.clone())
                    }))
            }));
            log = log.child(
                entries
                    .max_h(px(240.))
                    .overflow_y_scrollbar()
                    .id("tunnel-log"),
            );
        }
        column()
            .child(
                line()
                    .child(details("openAiTunnel.enable", &phase))
                    .child(toggle("tunnel-enable", status.enabled, false)),
            )
            .child(
                line()
                    .child(details(
                        "openAiTunnel.autoStart",
                        "openAiTunnel.autoStartDescription",
                    ))
                    .child(toggle("tunnel-auto-start", status.auto_start, true)),
            )
            .child(credentials)
            .child(log)
            .children(
                services
                    .tunnel_save_error
                    .as_deref()
                    .or(services.tunnel_error.as_deref())
                    .map(|error| hint(error).text_color(rgb(0xef4444))),
            )
    }

    fn pick_application(&mut self, edit: Option<String>, w: &Window, cx: &mut Context<Self>) {
        let adding = edit.is_none();
        let extension = edit.unwrap_or_else(|| {
            self.settings_state
                .extension
                .read(cx)
                .value()
                .trim()
                .to_lowercase()
        });
        if extension.trim_matches('.').is_empty() || extension.contains(['/', '\\']) {
            self.notify_error(
                "settings.fileAssociations",
                "settings.fileAssociationInvalidExtension",
                cx,
            );
            cx.notify();
            return;
        }
        let extension = if extension.starts_with('.') {
            extension
        } else {
            format!(".{extension}")
        };
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(w, async move |this, cx| {
            let path = match picker.await {
                Ok(Ok(Some(mut files))) => files.pop(),
                Ok(Ok(None)) => None,
                _ => {
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.notify_error("settings.fileAssociations", "common.error", cx)
                    });
                    return;
                }
            };
            if let Some(path) = path {
                let _ = this.update_in(cx, |this, w, cx| {
                    this.config
                        .file_associations
                        .insert(extension, path.to_string_lossy().into_owned());
                    if adding {
                        this.settings_state
                            .extension
                            .update(cx, |s, cx| s.set_value("", w, cx));
                    }
                    this.save_preferences(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn confirm_association_delete(&mut self, extension: String, cx: &mut Context<Self>) {
        let prompt = self.confirm_notification(
            "settings.fileAssociations",
            self.t("settings.fileAssociationDeleteConfirm")
                .replace("{extension}", &extension),
            "common.delete",
            notifications::NotificationKind::Info,
            cx,
        );
        cx.spawn(async move |view, cx| {
            if prompt.await == Ok(true) {
                let _ = view.update(cx, |this, cx| {
                    this.config.file_associations.remove(&extension);
                    this.save_preferences(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn associations(&self, cx: &Context<Self>) -> Div {
        let p = self.ui.palette();
        let entries = &self.config.file_associations;
        let control_height = self.font() * 1.5 + 22.;
        let button_height = (self.font() * 1.5 + 12.).max(32.);
        let edit_label = self.t("common.edit");
        let delete_label = self.t("common.delete");
        let actions_width = ((edit_label.chars().count() + delete_label.chars().count()) as f32
            * self.font()
            * 0.65
            + 88.)
            .max(240.);
        let extension_width = (self.t("settings.fileAssociationExtension").chars().count() as f32
            * self.font()
            * 0.65)
            .max(100.);
        let danger = |id: ElementId| {
            center()
                .id(id)
                .px(px(15.))
                .h(px(36.))
                .gap(px(8.))
                .rounded(px(8.))
                .font_weight(FontWeight::SEMIBOLD)
                .bg(rgb(0xef4444))
                .text_color(rgb(0xffffff))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0xf35c5c)))
        };
        let bar = row()
            .flex_wrap()
            .gap(px(10.))
            .child(
                div().flex_none().w(px(160.)).child(
                    self.text_input(&self.settings_state.extension, 10.)
                        .rounded(px(8.)),
                ),
            )
            .child(
                self.button("file-add", icon("plus", 16.), false)
                    .px(px(20.))
                    .h(px(control_height))
                    .child(self.t("settings.fileAssociationAdd"))
                    .on_click(cx.listener(|this, _, w, cx| this.pick_application(None, w, cx))),
            );
        let expanded = self.settings_state.expanded;
        let header_hover = Hsla::from(rgb(p.hover)).blend(rgba((p.text << 8) | 24).into());
        let mut table = self
            .surface()
            .w_full()
            .overflow_hidden()
            .bg(rgb(p.background))
            .child(
                row()
                    .id("files-expand")
                    .justify_between()
                    .cursor_pointer()
                    .px(px(16.))
                    .py(px(12.))
                    .rounded_t(px(7.))
                    .when(!expanded, |d| d.rounded(px(7.)))
                    .bg(rgb(p.hover))
                    .hover(move |d| d.bg(header_hover))
                    .font_weight(FontWeight::BOLD)
                    .child(format!(
                        "{} ({})",
                        self.t("settings.fileAssociations"),
                        entries.len()
                    ))
                    .child(icon(
                        if expanded {
                            "chevron-up"
                        } else {
                            "chevron-down"
                        },
                        16.,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_state.expanded = !this.settings_state.expanded;
                        cx.notify();
                    })),
            );
        if expanded {
            let line = || {
                row()
                    .w_full()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(10.))
                    .min_w(px(extension_width + actions_width + 160. + 44.))
            };
            let mut rows = column().bg(rgb(p.background)).child(
                line()
                    .bg(rgb(p.hover))
                    .font_weight(FontWeight::BOLD)
                    .child(
                        div()
                            .flex_none()
                            .w(px(extension_width))
                            .child(self.t("settings.fileAssociationExtension")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.t("settings.fileAssociationApplication")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(actions_width))
                            .child(self.t("settings.fileAssociationActions")),
                    ),
            );
            if entries.is_empty() {
                rows = rows.child(
                    center()
                        .py(px(14.))
                        .opacity(0.7)
                        .child(self.t("settings.fileAssociationEmpty")),
                );
            }
            for (i, (ext, path)) in entries.iter().enumerate() {
                let edit = ext.clone();
                let remove = ext.clone();
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                let name = if name.to_lowercase().ends_with(".exe") {
                    &name[..name.len() - 4]
                } else {
                    name
                };
                let button = |id, label: &str, glyph| {
                    self.button((id, i), icon(glyph, 14.), false)
                        .px(px(10.))
                        .gap(px(6.))
                        .h(px(button_height))
                        .child(label.to_owned())
                };
                let actions = row()
                    .flex_none()
                    .w(px(actions_width))
                    .gap(px(8.))
                    .justify_end()
                    .flex_wrap()
                    .child(
                        button("edit-association", &edit_label, "pen-line").on_click(cx.listener(
                            move |this, _, w, cx| this.pick_application(Some(edit.clone()), w, cx),
                        )),
                    )
                    .child(
                        danger(("remove-association", i).into())
                            .px(px(10.))
                            .gap(px(6.))
                            .h(px(button_height))
                            .child(icon("trash-2", 14.))
                            .child(delete_label.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_association_delete(remove.clone(), cx);
                            })),
                    );
                let tooltip = path.clone();
                rows = rows.child(
                    line()
                        .border_t_1()
                        .border_color(rgba(p.border))
                        .child(
                            div()
                                .flex_none()
                                .w(px(extension_width))
                                .font_weight(FontWeight::BOLD)
                                .truncate()
                                .child(ext.clone()),
                        )
                        .child(
                            div()
                                .id(("app", i))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(name.to_owned())
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(tooltip.clone())
                                        .build(w, cx)
                                }),
                        )
                        .child(actions),
                );
            }
            table = table.child(
                rows.w_full()
                    .h_auto()
                    .overflow_x_scrollbar()
                    .id("association-rows"),
            );
        }
        column().py(px(18.)).gap(px(16.)).child(bar).child(table)
    }
}
