use super::*;
use std::time::Duration;

const RELEASES: &str = "https://github.com/megoRU/YetAnotherSSHClient/releases";
const LATEST: &str = "https://api.github.com/repos/megoRU/YetAnotherSSHClient/releases/latest";

#[derive(Default)]
pub(super) enum ReleaseCheck {
    #[default]
    Idle,
    Pending,
    NoUpdate,
    Available(String),
    Failed,
}

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
}

async fn latest_release() -> Result<Option<String>, ()> {
    let response = reqwest::Client::builder()
        .user_agent(concat!("YetAnotherSSHClient/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| ())?
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| ())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let release: Release = response
        .error_for_status()
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())?;
    let version = |version: &str| {
        let fields: Vec<u64> = version
            .trim_start_matches('v')
            .split('.')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        <[u64; 3]>::try_from(fields).ok()
    };
    let latest = version(&release.tag_name).ok_or(())?;
    let current = version(env!("CARGO_PKG_VERSION")).ok_or(())?;
    Ok((latest > current).then_some(release.tag_name))
}

impl Client {
    pub(super) fn release_check_view(&self, cx: &Context<Self>) -> Div {
        let state = &self.settings_state.release_check;
        let pending = matches!(state, ReleaseCheck::Pending);
        let status = match state {
            ReleaseCheck::Idle | ReleaseCheck::Pending => None,
            ReleaseCheck::NoUpdate => Some(self.t("settings.noUpdates")),
            ReleaseCheck::Available(version) => Some(
                self.t("gpui.releaseAvailable")
                    .replace("{version}", version),
            ),
            ReleaseCheck::Failed => Some(self.t("gpui.releaseCheckFailed")),
        };
        column()
            .gap(px(8.))
            .items_end()
            .child(
                self.button("updates", icon("refresh-cw", 14.), false)
                    .child(self.t(if pending {
                        "common.loading"
                    } else {
                        "settings.checkUpdates"
                    }))
                    .when(pending, |d| d.opacity(0.5).cursor_default())
                    .when(!pending, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            this.settings_state.release_check = ReleaseCheck::Pending;
                            let result = this.runtime.spawn(latest_release());
                            cx.spawn(async move |view, cx| {
                                let state = match result.await {
                                    Ok(Ok(Some(tag))) => ReleaseCheck::Available(tag),
                                    Ok(Ok(None)) => ReleaseCheck::NoUpdate,
                                    _ => ReleaseCheck::Failed,
                                };
                                let _ = view.update(cx, |this, cx| {
                                    this.settings_state.release_check = state;
                                    cx.notify();
                                });
                            })
                            .detach();
                            cx.notify();
                        }))
                    }),
            )
            .children(status.map(|status| {
                div()
                    .text_color(rgb(self.ui.palette().muted))
                    .text_size(px(self.font() - 1.))
                    .child(status)
            }))
            .when(matches!(state, ReleaseCheck::Available(_)), |d| {
                d.child(
                    self.button("release-page", self.t("gpui.openReleasePage"), false)
                        .child(icon("external-link", 14.))
                        .on_click(|_, _, cx| cx.open_url(RELEASES)),
                )
            })
    }
}
