use super::*;
use yassh_gpui::{backup_restore, mcp, secrets, vault};

impl Client {
    fn backup_needs_recovery(&self) -> bool {
        self.config.encryption.is_some()
            && self.config.secrets_in_system_store != Some(true)
            && config::has_sealed_secrets(&self.config)
    }

    pub(crate) fn check_backup_vault(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.config_error || !self.backup_needs_recovery() || vault::is_unlocked() {
            return;
        }

        self.settings_state.vault_checking = true;
        let config = self.config.clone();
        let task = self
            .runtime
            .spawn(async move { secrets::ensure_recovered(&config).await });
        cx.spawn_in(w, async move |view, cx| {
            let recovered = task.await.unwrap_or(false);
            let _ = view.update_in(cx, |this, w, cx| {
                this.settings_state.vault_checking = false;
                if !recovered && this.backup_needs_recovery() && this.config.is_onboarding_completed
                {
                    this.settings_state.vault_unlock_prompt = true;
                    this.settings_state.recovery_input.update(cx, |field, cx| {
                        field.set_placeholder(this.t("vault.keyPlaceholder"), w, cx);
                        field.focus(w, cx);
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn backup_busy(&self) -> bool {
        self.settings_state.backup_busy || self.settings_state.vault_checking
    }

    pub(super) fn import_backup(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.backup_busy() {
            return;
        }
        self.settings_state.backup_busy = true;
        let runtime = self.runtime.clone();
        let picker = cx.prompt_for_paths_with_extension(
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(self.t("settings.import").into()),
            },
            "json",
        );
        cx.spawn_in(w, async move |view, cx| {
            let path = match picker.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                Ok(Ok(None)) => None,
                _ => {
                    let _ = view.update_in(cx, |this, _, cx| {
                        this.settings_state.backup_busy = false;
                        this.notify_error("settings.import", "common.error", cx);
                    });
                    return;
                }
            };
            let Some(path) = path else {
                let _ = view.update_in(cx, |this, _, cx| {
                    this.settings_state.backup_busy = false;
                    cx.notify();
                });
                return;
            };
            if !is_json_path(&path) {
                let _ = view.update_in(cx, |this, _, cx| {
                    this.settings_state.backup_busy = false;
                    this.notify_error("settings.import", "settings.selectJson", cx);
                });
                return;
            }
            let prepared = runtime
                .spawn(backup_restore::prepare_config_restore(path))
                .await;
            let config = match prepared {
                Ok(Ok(config)) => config,
                result => {
                    let _ = view.update_in(cx, |this, _, cx| {
                        this.settings_state.backup_busy = false;
                        let error = match result {
                            Ok(Err(err)) => err.localized(),
                            _ => "errors.invalidConfigFormat".into(),
                        };
                        this.notify_error("settings.import", &error, cx);
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(confirm) = view.update_in(cx, |this, _, cx| {
                this.confirm_notification(
                    "settings.import",
                    this.t("settings.importReplaceConfirm"),
                    "common.confirm",
                    notifications::NotificationKind::Info,
                    cx,
                )
            }) else {
                return;
            };
            if confirm.await != Ok(true) {
                let _ = view.update_in(cx, |this, _, cx| {
                    this.settings_state.backup_busy = false;
                    cx.notify();
                });
                return;
            }
            let Ok(task) = view.update_in(cx, |this, _, cx| {
                let tabs: Vec<_> = this.remotes.keys().copied().collect();
                for tab in tabs {
                    this.close_remote(tab, cx);
                }
                this.services.mcp_busy = true;
                let backend = this.services.backend.clone();
                this.runtime.spawn(async move {
                    let _operation = backend.mcp_operations.lock().await;
                    mcp::stop(&backend.host, &backend.mcp, mcp::StopReason::Disable).await;
                    backup_restore::apply_config_restore(config).await
                })
            }) else {
                return;
            };
            let result = task.await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.settings_state.backup_busy = false;
                this.services.mcp_busy = false;
                match result {
                    Ok(Ok(config)) => {
                        this.home_state = Default::default();
                        this.settings_state.vault_locked = false;
                        this.apply_backup_config(config, w, cx);
                        let answer = this.confirm_notification(
                            "settings.import",
                            this.t("settings.importSuccess"),
                            "settings.exitApp",
                            notifications::NotificationKind::Success,
                            cx,
                        );
                        cx.spawn(async move |_view, cx| {
                            if answer.await == Ok(true) {
                                let _ = _view.update(cx, |this, cx| {
                                    this.preferences.flush();
                                    cx.quit();
                                });
                            }
                        })
                        .detach();
                    }
                    Ok(Err(err)) => this.notify_error("settings.import", &err.localized(), cx),
                    Err(_) => this.notify_error("settings.import", "common.error", cx),
                }
                let backend = this.services.backend.clone();
                this.runtime.spawn(async move {
                    backend.sync_mcp().await;
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn confirm_regeneration(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.backup_busy() {
            return;
        }
        let prompt = self.confirm_notification(
            "vault.regenerate",
            self.t("settings.regenerateKeyWarning"),
            "common.yes",
            notifications::NotificationKind::Info,
            cx,
        );
        self.settings_state.backup_busy = true;
        let runtime = self.runtime.clone();
        cx.spawn_in(w, async move |view, cx| {
            if prompt.await != Ok(true) {
                let _ = view.update_in(cx, |this, _, cx| {
                    this.settings_state.backup_busy = false;
                    cx.notify();
                });
                return;
            }
            let result = runtime.spawn(backup_restore::regenerate_key()).await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.settings_state.backup_busy = false;
                match result {
                    Ok(Ok(Some(material))) => {
                        this.apply_backup_config(material.config, w, cx);
                        this.settings_state.vault_locked = false;
                        this.settings_state.new_recovery_key = Some(material.recovery_key);
                    }
                    Ok(Ok(None)) => {
                        this.settings_state.vault_locked = true;
                        this.notify_error("vault.regenerate", "vault.regenerateLocked", cx);
                    }
                    Ok(Err(err)) => this.notify_error("vault.regenerate", &err.localized(), cx),
                    Err(_) => this.notify_error("vault.regenerate", "vault.regenerateFailed", cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_backup_config(&mut self, config: AppConfig, w: &mut Window, cx: &mut Context<Self>) {
        self.config = config;
        self.config_error = false;
        config::cache_runtime_config(self.config.clone());
        self.save_preferences(cx);
        self.volume.update(cx, |slider, cx| {
            slider.set_value(self.config.sftp_sound_volume * 100., w, cx)
        });
        self.sync_theme(w, cx);
    }

    pub(super) fn backup_unlock(&self, cx: &Context<Self>) -> Option<Div> {
        if self.settings_state.vault_checking
            || self.settings_state.vault_unlock_prompt
            || vault::is_unlocked()
            || !(self.settings_state.vault_locked || self.backup_needs_recovery())
        {
            return None;
        }
        let busy = self.settings_state.backup_busy;
        Some(
            column()
                .gap(px(8.))
                .py(px(16.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.t("vault.unlockTitle")),
                )
                .child(self.t("vault.unlockDesc"))
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            div().max_w(px(400.)).flex_1().child(
                                self.text_input(&self.settings_state.recovery_input, 8.)
                                    .disabled(busy),
                            ),
                        )
                        .child(
                            self.button("unlock-backup", self.t("vault.unlockAction"), true)
                                .when(busy, |d| d.opacity(0.55).cursor_default())
                                .when(!busy, |d| {
                                    d.on_click(
                                        cx.listener(|this, _, w, cx| this.unlock_backup(w, cx)),
                                    )
                                }),
                        ),
                ),
        )
    }

    pub(super) fn unlock_backup(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.backup_busy() {
            return;
        }
        let key = self
            .settings_state
            .recovery_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if key.is_empty() {
            return;
        }
        self.settings_state.backup_busy = true;
        let task = self
            .runtime
            .spawn(async move { backup_restore::unlock_key(&key).await });
        cx.spawn_in(w, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.settings_state.backup_busy = false;
                this.settings_state
                    .recovery_input
                    .update(cx, |s, cx| s.set_value("", w, cx));
                match result {
                    Ok(Ok(Some(config))) => {
                        this.settings_state.vault_locked = false;
                        this.settings_state.vault_unlock_prompt = false;
                        this.apply_backup_config(config, w, cx);
                    }
                    Ok(Err(err)) => this.notify_error("vault.unlockTitle", &err.localized(), cx),
                    _ => this.notify_error("vault.unlockTitle", "vault.invalidKey", cx),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn vault_unlock_overlay(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.settings_state.vault_unlock_prompt || vault::is_unlocked() {
            return None;
        }
        let p = self.ui.palette();
        let busy = self.backup_busy();
        let has_key = !self
            .settings_state
            .recovery_input
            .read(cx)
            .value()
            .trim()
            .is_empty();
        Some(
            center()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x00000080))
                .child(
                    self.surface()
                        .w(px(450.))
                        .max_w(relative(0.9))
                        .rounded(px(20.))
                        .p(px(32.))
                        .shadow_lg()
                        .child(
                            column()
                                .items_center()
                                .gap(px(20.))
                                .child(
                                    center()
                                        .size(px(64.))
                                        .rounded(px(20.))
                                        .bg(rgb(p.accent))
                                        .child(icon("lock", 32.).text_color(rgb(0xffffff))),
                                )
                                .child(
                                    column()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .font_weight(FontWeight::BOLD)
                                                .text_size(px(self.font() * 1.4))
                                                .text_center()
                                                .child(self.t("vault.unlockTitle")),
                                        )
                                        .child(
                                            div()
                                                .text_center()
                                                .text_color(rgb(p.muted))
                                                .child(self.t("vault.unlockDesc")),
                                        ),
                                )
                                .child(
                                    self.text_input(&self.settings_state.recovery_input, 14.)
                                        .disabled(busy),
                                )
                                .child(
                                    self.button("vault-unlock-popup", icon("lock-open", 18.), true)
                                        .w_full()
                                        .h(px(46.))
                                        .child(self.t("vault.unlockAction"))
                                        .when(busy || !has_key, |d| d.opacity(0.5).cursor_default())
                                        .when(!busy && has_key, |d| {
                                            d.on_click(cx.listener(|this, _, w, cx| {
                                                this.unlock_backup(w, cx)
                                            }))
                                        }),
                                )
                                .child(
                                    self.button(
                                        "vault-unlock-dismiss",
                                        self.t("common.close"),
                                        false,
                                    )
                                    .w_full()
                                    .h(px(42.))
                                    .when(busy, |d| d.opacity(0.5).cursor_default())
                                    .when(!busy, |d| {
                                        d.on_click(cx.listener(|this, _, _, cx| {
                                            this.settings_state.vault_unlock_prompt = false;
                                            cx.notify();
                                        }))
                                    }),
                                ),
                        ),
                ),
        )
    }

    pub(crate) fn backup_key_overlay(&self, cx: &Context<Self>) -> Option<Div> {
        let recovery_key = self.settings_state.new_recovery_key.as_ref()?.clone();
        let copy = recovery_key.clone();
        Some(
            center()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000080))
                .occlude()
                .child(
                    self.surface().w(px(560.)).max_w_full().p(px(24.)).child(
                        column()
                            .gap(px(16.))
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .child(self.t("vault.newKeyTitle")),
                            )
                            .child(self.t("vault.keyDesc"))
                            .child(self.surface().p(px(12.)).child(recovery_key))
                            .child(self.t("vault.keyWarning"))
                            .child(
                                row()
                                    .justify_end()
                                    .gap(px(8.))
                                    .child(
                                        self.button("recovery-copy", self.t("common.copy"), false)
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy.clone(),
                                                ))
                                            }),
                                    )
                                    .child(
                                        self.button(
                                            "recovery-confirm",
                                            self.t("common.confirm"),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.settings_state.new_recovery_key = None;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    ),
                ),
        )
    }
}
