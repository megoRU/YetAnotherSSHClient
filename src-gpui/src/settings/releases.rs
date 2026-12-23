use super::*;
use crate::updater::{self, Progress};

const RELEASES: &str = "https://github.com/megoRU/YetAnotherSSHClient/releases";

#[derive(Default)]
pub(super) enum ReleaseCheck {
    #[default]
    Idle,
    Pending,
    NoUpdate,
    Available(Box<updater::Release>),
    Downloading(Progress),
    Ready(Box<updater::Downloaded>),
    Installing,
    Failed(&'static str),
}

impl Client {
    fn update_action(&mut self, cx: &mut Context<Self>) {
        use ReleaseCheck::*;
        let error = match &self.settings_state.release_check {
            Available(_) => "gpui.downloadFailed",
            Ready(_) if self.settings_state.can_close() && !self.config_error => {
                "gpui.installFailed"
            }
            Idle | NoUpdate | Failed(_) => "gpui.releaseCheckFailed",
            _ => return,
        };
        let state = std::mem::take(&mut self.settings_state.release_check);
        let runtime = self.runtime.clone();
        let task = match state {
            Available(release) => {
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
            _ => {
                self.settings_state.release_check = Pending;
                runtime.spawn_blocking(|| {
                    updater::check().map(|release| match release {
                        Some(r) => Available(Box::new(r)),
                        None => NoUpdate,
                    })
                })
            }
        };
        cx.spawn(async move |view, cx| {
            let state = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .unwrap_or_else(|message| {
                    yassh_gpui::logger::warn("Updater", &message);
                    Failed(error)
                });
            let _ = view.update(cx, |this, cx| {
                let quit = matches!(state, Installing);
                this.settings_state.release_check = state;
                cx.notify();
                if quit {
                    cx.quit();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn release_check_view(&self, cx: &Context<Self>) -> Div {
        use ReleaseCheck::*;
        let state = &self.settings_state.release_check;
        let (label, status, enabled) = match state {
            Idle => ("settings.checkUpdates", None, true),
            Pending => ("settings.checkingUpdates", None, false),
            NoUpdate => (
                "settings.checkUpdates",
                Some(self.t("settings.noUpdates")),
                true,
            ),
            Available(r) => (
                "settings.downloadUpdate",
                Some(
                    self.t("gpui.releaseAvailable")
                        .replace("{version}", &r.version),
                ),
                true,
            ),
            Downloading(Progress::Downloading(done, total)) => (
                "settings.downloadingUpdate",
                total
                    .filter(|n| *n > 0)
                    .map(|total| format!("{}%", done.saturating_mul(100) / total)),
                false,
            ),
            Downloading(Progress::Verifying) => ("gpui.verifying", None, false),
            Ready(_) => (
                "settings.restartAndInstall",
                Some(self.t("settings.readyToInstall")),
                self.settings_state.can_close() && !self.config_error,
            ),
            Installing => ("settings.installingUpdate", None, false),
            Failed(key) => ("settings.checkUpdates", Some(self.t(key)), true),
        };
        column()
            .gap(px(8.))
            .items_end()
            .child(
                self.button(
                    "updates",
                    icon(
                        if matches!(state, Available(_)) {
                            "download"
                        } else {
                            "refresh-cw"
                        },
                        14.,
                    ),
                    false,
                )
                .child(self.t(label))
                .when(!enabled, |d| d.opacity(0.5).cursor_default())
                .when(enabled, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.update_action(cx)))
                }),
            )
            .children(status.map(|status| {
                div()
                    .text_color(rgb(self.ui.palette().muted))
                    .text_size(px(self.font() - 1.))
                    .child(status)
            }))
            .when(matches!(state, Available(_) | Failed(_)), |d| {
                d.child(
                    self.button("release-page", self.t("gpui.openReleasePage"), false)
                        .child(icon("external-link", 14.))
                        .on_click(|_, _, cx| cx.open_url(RELEASES)),
                )
            })
    }
}
