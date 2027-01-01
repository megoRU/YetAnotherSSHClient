use super::*;
use crate::updater::{self, Progress};

#[derive(Default)]
pub(super) enum ReleaseCheck {
    #[default]
    Idle,
    Pending,
    NoUpdate,
    Available,
    Downloading(Progress),
    Ready(Box<updater::Downloaded>),
    Installing,
    Failed(&'static str),
}

impl Client {
    pub(crate) fn start_update_checks(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |view, cx| {
            let mut delay = std::time::Duration::from_secs(5);
            loop {
                cx.background_executor().timer(delay).await;
                delay = std::time::Duration::from_secs(6 * 60 * 60);
                if view
                    .update(cx, |this, cx| {
                        if matches!(
                            this.settings_state.release_check,
                            ReleaseCheck::Idle | ReleaseCheck::NoUpdate
                        ) && this
                            .settings_state
                            .last_release_check
                            .is_none_or(|last| last.elapsed() >= delay)
                        {
                            this.check_release(false, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn check_release(&mut self, manual: bool, cx: &mut Context<Self>) {
        self.settings_state.last_release_check = Some(std::time::Instant::now());
        self.settings_state.release_check = ReleaseCheck::Pending;
        self.settings_state.release_info = None;
        self.settings_state.show_release_notes = false;
        let task = self.runtime.spawn_blocking(updater::check);
        cx.spawn(async move |view, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = view.update(cx, |this, cx| {
                this.settings_state.release_check = match result {
                    Ok(Some(release)) => {
                        if release.notes.is_none() {
                            this.load_release_notes(release.version.clone(), cx);
                        }
                        this.settings_state.release_info = Some(release);
                        ReleaseCheck::Available
                    }
                    Ok(None) => ReleaseCheck::NoUpdate,
                    Err(message) => {
                        yassh_gpui::logger::warn("Updater", &message);
                        if manual {
                            let details =
                                format!("{}\n\n{message}", this.t("gpui.releaseCheckFailed"));
                            this.notify_error("settings.updates", &details, cx);
                            ReleaseCheck::Failed("gpui.releaseCheckFailed")
                        } else {
                            ReleaseCheck::Idle
                        }
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_release_notes(&self, version: String, cx: &mut Context<Self>) {
        let requested = version.clone();
        let task = self
            .runtime
            .spawn_blocking(move || updater::fetch_release_notes(&requested));
        cx.spawn(async move |view, cx| {
            if let Ok(Some(notes)) = task.await {
                let _ = view.update(cx, |this, cx| {
                    if let Some(release) = this.settings_state.release_info.as_mut()
                        && release.version == version
                        && release.notes.is_none()
                    {
                        release.notes = Some(notes);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn can_install_update(&self) -> bool {
        self.settings_state.can_close() && !self.config_error
    }

    fn update_action(&mut self, cx: &mut Context<Self>) {
        use ReleaseCheck::*;
        let state = &self.settings_state.release_check;
        if matches!(state, Idle | NoUpdate | Failed(_)) {
            self.check_release(true, cx);
            return;
        }
        let error = match state {
            Available => "gpui.downloadFailed",
            Ready(_) if self.can_install_update() => {
                "gpui.installFailed"
            }
            _ => return,
        };
        let state = std::mem::take(&mut self.settings_state.release_check);
        let runtime = self.runtime.clone();
        let task = match state {
            Available => {
                let Some(release) = self.settings_state.release_info.clone() else {
                    self.check_release(true, cx);
                    return;
                };
                self.settings_state.release_check = Downloading(Progress::Downloading(0, None));
                let (tx, mut rx) = tokio::sync::watch::channel(Progress::Downloading(0, None));
                cx.spawn(async move |view, cx| {
                    while rx.changed().await.is_ok() {
                        let progress = *rx.borrow_and_update();
                        if view
                            .update(cx, |this, cx| {
                                if matches!(this.settings_state.release_check, Downloading(_)) {
                                    this.settings_state.release_check = Downloading(progress);
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                runtime.spawn_blocking(move || {
                    updater::download(&release, |p| {
                        let _ = tx.send(p);
                    })
                    .map(|p| Ready(Box::new(p)))
                })
            }
            Ready(package) => {
                self.settings_state.release_check = Installing;
                self.preferences.flush();
                #[cfg(unix)]
                let backend = self.services.backend.clone();
                runtime.spawn(async move {
                    #[cfg(unix)]
                    backend.shutdown().await;
                    let result = tokio::task::spawn_blocking(move || updater::install(*package))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r);
                    #[cfg(unix)]
                    if result.is_err() {
                        backend.resume_after_update().await;
                    }
                    result.map(|_| Installing)
                })
            }
            _ => unreachable!(),
        };
        cx.spawn(async move |view, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = view.update(cx, |this, cx| {
                this.settings_state.release_check = match result {
                    Ok(state) => state,
                    Err(message) => {
                        yassh_gpui::logger::warn("Updater", &message);
                        let details = format!("{}\n\n{message}", this.t(error));
                        this.notify_error("settings.updates", &details, cx);
                        // The release remains available for another download attempt.
                        Available
                    }
                };
                cx.notify();
                if matches!(this.settings_state.release_check, Installing) {
                    cx.quit();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn release_status(&self) -> String {
        use ReleaseCheck::*;
        match &self.settings_state.release_check {
            Idle | NoUpdate => self.t("settings.latestVersionInstalled"),
            Pending => self.t("settings.checkingUpdates"),
            Available => self.t("settings.newVersionAvailableNotice").replace(
                "{version}",
                self.settings_state
                    .release_info
                    .as_ref()
                    .map_or("", |r| r.version.as_str()),
            ),
            Downloading(Progress::Downloading(..)) => self.t("settings.downloadingUpdate"),
            Downloading(Progress::Verifying) => self.t("gpui.verifying"),
            Ready(_) => self.t("settings.readyToInstall"),
            Installing => self.t("settings.installingUpdate"),
            Failed(key) => format!("{}: {}", self.t("common.error"), self.t(key)),
        }
    }

    pub(crate) fn title_bar_update(
        &self,
        label_size: Option<f32>,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        use ReleaseCheck::*;
        let state = &self.settings_state.release_check;
        let (label, glyph, percent) = match state {
            Available => (self.t("settings.updateAvailable"), Some("update-download"), None),
            Downloading(progress) => {
                let text = self.t("settings.updateDownloading");
                let percent = match *progress {
                    Progress::Downloading(done, Some(total)) if total > 0 => {
                        Some((done.saturating_mul(100) / total).min(100))
                    }
                    Progress::Downloading(..) => None,
                    // Файл уже скачан. До проверки подписи установку не предлагаем.
                    Progress::Verifying => Some(100),
                };
                let label = match percent {
                    Some(value) => format!("{value}% {text}"),
                    None => text,
                };
                (label, None, percent)
            }
            Ready(_) | Installing => (self.t("settings.updateInstall"), Some("refresh-cw"), None),
            Idle | Pending | NoUpdate | Failed(_) => return None,
        };
        let install = matches!(state, Ready(_) | Installing);
        let enabled = matches!(state, Available)
            || (matches!(state, Ready(_)) && self.can_install_update());
        let highlighted = enabled || matches!(state, Installing);
        let p = self.ui.palette();
        let name = match state {
            Available => format!("{label} · {}", self.t("settings.downloadUpdate")),
            Ready(_) => self.t("settings.restartAndInstall"),
            Installing | Downloading(Progress::Verifying) => self.release_status(),
            _ => label.clone(),
        };
        let id = if install { "title-install" } else { "title-update" };
        let (control, icon_size) = shell::title_action(id, label_size);
        let mut control = control
            .role(if glyph.is_some() && !matches!(state, Installing) {
                Role::Button
            } else {
                Role::Status
            })
            .aria_label(name.clone())
            .when(label_size.is_none(), |d| {
                d.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(name.clone()).build(window, cx)
                })
            })
            .bg(rgb(p.surface))
            .text_color(rgb(p.text));
        if let Some(glyph) = glyph {
            control = control
                .child(icon(glyph, icon_size))
                .when(highlighted, |d| {
                    d.bg(rgb(ui::UPDATE_MINT))
                        .text_color(rgb(0x101116))
                        .hover(|d| d.bg(rgb(0x9af6db)))
                })
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|d| d.border_2().border_color(rgb(0x101116)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Не выполнять установку по запоздалому нажатию на скачивание.
                            let current = &this.settings_state.release_check;
                            if matches!((install, current), (false, Available) | (true, Ready(_))) {
                                this.update_action(cx);
                            }
                        }))
                })
                .when(!highlighted, |d| d.text_color(rgb(p.muted)));
        } else if let (None, Some(percent)) = (label_size, percent) {
            control = control
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("{percent}%"));
        } else if cx.reduce_motion() {
            control = control.child(
                icon("loader-circle", icon_size).text_color(rgb(p.update_indicator())),
            );
        } else {
            control = control.child(remote::connection_spinner(
                "title-update-progress",
                icon_size,
                p.update_indicator(),
                850,
            ));
        }
        Some(control.when(label_size.is_some(), |d| d.child(label)))
    }

    pub(super) fn release_check_view(&self, cx: &Context<Self>) -> Div {
        use ReleaseCheck::*;
        let state = &self.settings_state.release_check;
        let (label, glyph, enabled) = match state {
            Idle | NoUpdate | Failed(_) => {
                (self.t("settings.checkUpdates"), Some("refresh-cw"), true)
            }
            Pending => (
                self.t("settings.checkingUpdates"),
                Some("refresh-cw"),
                false,
            ),
            Available => (self.t("settings.downloadUpdate"), None, true),
            Downloading(Progress::Downloading(done, Some(total))) if *total > 0 => (
                self.t("settings.downloadingButton")
                    .replace("{downloaded}", &(done / (1024 * 1024)).to_string())
                    .replace("{total}", &total.div_ceil(1024 * 1024).to_string()),
                Some("download"),
                false,
            ),
            Downloading(Progress::Downloading(..)) => (
                self.t("settings.downloadingUpdate"),
                Some("download"),
                false,
            ),
            Downloading(Progress::Verifying) => (self.t("gpui.verifying"), None, false),
            Ready(_) => (
                self.t("settings.restartAndInstall"),
                None,
                self.can_install_update(),
            ),
            Installing => (self.t("settings.installingUpdate"), None, false),
        };
        let available = self.settings_state.release_info.is_some();
        row()
            .flex_none()
            .gap(px(10.))
            .when(available, |d| {
                d.child(
                    self.button("release-notes", icon("file-text", 14.), false)
                        .child(self.t("settings.whatsNew"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_state.show_release_notes =
                                !this.settings_state.show_release_notes;
                            cx.notify();
                        })),
                )
            })
            .child(
                self.button(
                    "updates",
                    row()
                        .gap(px(8.))
                        .children(glyph.map(|name| icon(name, 14.)))
                        .child(label),
                    available,
                )
                .when(!enabled, |d| d.opacity(0.5).cursor_default())
                .when(enabled, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.update_action(cx)))
                }),
            )
    }

    pub(super) fn release_notes_view(&self) -> Option<Div> {
        if !self.settings_state.show_release_notes {
            return None;
        }
        let release = self.settings_state.release_info.as_ref()?;
        let notes = release.notes.as_deref();
        Some(
            self.surface()
                .mt(px(16.))
                .p(px(20.))
                .w_full()
                .text_size(px((self.font() * 0.92).max(10.)))
                .line_height(relative(1.6))
                .when(notes.is_none(), |d| {
                    d.text_color(rgb(self.ui.palette().muted))
                })
                .child(gpui_base::SelectableText::new(
                    "release-notes-text",
                    notes
                        .map(str::to_owned)
                        .unwrap_or_else(|| self.t("settings.noReleaseNotes")),
                )),
        )
    }
}
