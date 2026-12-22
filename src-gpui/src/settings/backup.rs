use super::*;
use yassh_gpui::{backup_restore, mcp, secrets, vault};

impl Client {
    fn backup_needs_recovery(&self) -> bool {
        self.config.encryption.is_some()
            && self.config.secrets_in_system_store != Some(true)
            && config::has_sealed_secrets(&self.config)
    }

    pub(crate) fn check_backup_vault(&mut self, cx: &mut Context<Self>) {
        if self.config_error || !self.backup_needs_recovery() || vault::is_unlocked() {
            return;
        }

        self.settings_state.vault_checking = true;
        let config = self.config.clone();
        let task = self
            .runtime
            .spawn(async move { secrets::ensure_recovered(&config).await });
        cx.spawn(async move |view, cx| {
            let _ = task.await;
            let _ = view.update(cx, |this, cx| {
                this.settings_state.vault_checking = false;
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
        self.settings_state.notice = None;
        let runtime = self.runtime.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(self.t("settings.import").into()),
        });
        cx.spawn_in(w, async move |view, cx| {
            let path = match picker.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                _ => None,
            };
            let Some(path) = path else {
                let _ = view.update_in(cx, |this, _, cx| {
                    this.settings_state.backup_busy = false;
                    cx.notify();
                });
                return;
            };
            let prepared = runtime
                .spawn(backup_restore::prepare_config_restore(path))
                .await;
            let config = match prepared {
                Ok(Ok(config)) => config,
                result => {
                    let _ = view.update_in(cx, |this, _, cx| {
                        this.settings_state.backup_busy = false;
                        this.settings_state.notice = Some(match result {
                            Ok(Err(err)) => err.localized(),
                            _ => "errors.invalidConfigFormat".into(),
                        });
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(confirm) = view.update_in(cx, |this, w, cx| {
                let answers = [
                    PromptButton::ok(this.t("common.confirm")),
                    PromptButton::cancel(this.t("common.cancel")),
                ];
                w.prompt(
                    PromptLevel::Warning,
                    &this.t("settings.import"),
                    Some(&this.t("settings.importReplaceConfirm")),
                    &answers,
                    cx,
                )
            }) else {
                return;
            };
            if confirm.await != Ok(0) {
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
                        this.settings_state.notice = Some("settings.importSuccess".into());
                    }
                    Ok(Err(err)) => this.settings_state.notice = Some(err.localized()),
                    Err(_) => this.settings_state.notice = Some("common.error".into()),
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
        let answers = [
            PromptButton::ok(self.t("common.confirm")),
            PromptButton::cancel(self.t("common.cancel")),
        ];
        let prompt = w.prompt(
            PromptLevel::Warning,
            &self.t("vault.regenerate"),
            Some(&self.t("settings.regenerateKeyWarning")),
            &answers,
            cx,
        );
        self.settings_state.backup_busy = true;
        self.settings_state.notice = None;
        let runtime = self.runtime.clone();
        cx.spawn_in(w, async move |view, cx| {
            if prompt.await != Ok(0) {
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
                        this.settings_state.notice = Some("vault.regenerateLocked".into());
                    }
                    Ok(Err(err)) => this.settings_state.notice = Some(err.localized()),
                    Err(_) => this.settings_state.notice = Some("vault.regenerateFailed".into()),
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

    fn unlock_backup(&mut self, w: &Window, cx: &mut Context<Self>) {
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
                this.settings_state.notice = match result {
                    Ok(Ok(Some(config))) => {
                        this.settings_state.vault_locked = false;
                        this.apply_backup_config(config, w, cx);
                        None
                    }
                    Ok(Err(err)) => Some(err.localized()),
                    _ => Some("vault.invalidKey".into()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
