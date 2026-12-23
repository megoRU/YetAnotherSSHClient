use super::*;
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;
use yassh_gpui::{mcp, mcp_host, openai_tunnel as tunnel, telemetry};

#[derive(Clone, Default)]
pub(super) struct Backend {
    pub host: mcp_host::AppHandle,
    pub mcp: Arc<mcp::McpState>,
    pub tunnel: Arc<tunnel::TunnelState>,
    pub mcp_operations: Arc<Mutex<()>>,
    telemetry_operations: Arc<Mutex<()>>,
}

impl Backend {
    pub async fn sync_mcp(&self) {
        let _operation = self.mcp_operations.lock().await;
        mcp::sync_state(&self.host, &self.mcp).await;
    }

    #[cfg(unix)]
    pub(crate) async fn resume_after_update(&self) {
        self.sync_mcp().await;
        tunnel::initialize(&self.host, &self.tunnel, &self.mcp).await;
    }

    pub async fn shutdown(&self) {
        tokio::join!(
            tunnel::shutdown(&self.tunnel),
            mcp::stop(&self.host, &self.mcp, mcp::StopReason::AppExit),
        );
    }
}

pub(super) struct Services {
    pub backend: Backend,
    pub mcp_status: Option<mcp::McpStatus>,
    pub mcp_busy: bool,
    pub tunnel_status: Option<tunnel::TunnelStatus>,
    pub tunnel_error: Option<String>,
    pub tunnel_save_error: Option<String>,
    pub tunnel_busy: bool,
    pub tunnel_id: Entity<InputState>,
    pub tunnel_key: Entity<InputState>,
    pub replacing_key: bool,
    pub telemetry_busy: bool,
    answering: Option<String>,
}

impl Services {
    pub fn new(backend: Backend, w: &mut Window, cx: &mut Context<Client>) -> Self {
        let tunnel_id = input(String::new(), false, w, cx);
        let tunnel_key = input(String::new(), true, w, cx);
        for field in [&tunnel_id, &tunnel_key] {
            cx.subscribe(field, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
        }
        Self {
            backend,
            mcp_status: None,
            mcp_busy: false,
            tunnel_status: None,
            tunnel_error: None,
            tunnel_save_error: None,
            tunnel_busy: false,
            tunnel_id,
            tunnel_key,
            replacing_key: false,
            telemetry_busy: false,
            answering: None,
        }
    }
}

impl Client {
    pub(super) fn start_services(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.config_error {
            return;
        }
        if self.config.client_id.is_empty() {
            self.config.client_id = yassh_gpui::paths::new_uuid();
            self.save_preferences(cx);
        }
        config::cache_runtime_config(self.config.clone());
        let backend = self.services.backend.clone();
        let startup = backend.clone();
        self.runtime.spawn(async move {
            startup.sync_mcp().await;
            tunnel::initialize(&startup.host, &startup.tunnel, &startup.mcp).await;
        });
        let telemetry_backend = backend.clone();
        self.runtime.spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let _operation = telemetry_backend.telemetry_operations.lock().await;
            telemetry::send().await;
        });
        let runtime = self.runtime.clone();
        cx.spawn_in(w, async move |view, cx| {
            loop {
                let revision = backend.host.log_revision();
                let Ok(log_target) = view.update(cx, |this, _| {
                    let Page::Remote(tab) = this.page else {
                        return None;
                    };
                    let mcp = this.mcp_tabs.get(&tab)?;
                    if !this.config.mcp_enabled || mcp.log_revision == Some(revision) {
                        return None;
                    }
                    Some((tab, mcp.server.id.clone()?))
                }) else {
                    break;
                };
                let backend = backend.clone();
                let response = runtime
                    .spawn(async move {
                        let mcp_status = mcp::status(&backend.mcp).await;
                        let tunnel_status =
                            tunnel::get_status(&backend.host, &backend.tunnel, &backend.mcp).await;
                        let logs = match log_target {
                            Some((tab, id)) => Some((tab, mcp::logs(&backend.mcp, &id).await)),
                            None => None,
                        };
                        (mcp_status, tunnel_status, logs)
                    })
                    .await;
                if view
                    .update_in(cx, |this, w, cx| {
                        if let Ok((mcp_status, tunnel_status, logs)) = response {
                            this.update_services(mcp_status, tunnel_status, w, cx);
                            if let Some((tab, logs)) = logs
                                && let Some(mcp) = this.mcp_tabs.get_mut(&tab)
                            {
                                mcp.update_logs(revision, logs);
                                if this.page == Page::Remote(tab) {
                                    cx.notify();
                                }
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    fn update_services(
        &mut self,
        mcp_status: mcp::McpStatus,
        tunnel_status: yassh_gpui::error::AppResult<tunnel::TunnelStatus>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let services = &mut self.services;
        let mut changed = services.mcp_status.as_ref().is_none_or(|old| {
            old.state != mcp_status.state
                || old.error != mcp_status.error
                || !old
                    .agents
                    .iter()
                    .map(|a| (&a.id, &a.name, &a.version))
                    .eq(mcp_status
                        .agents
                        .iter()
                        .map(|a| (&a.id, &a.name, &a.version)))
                || old
                    .pending_confirmations
                    .iter()
                    .map(|r| &r.id)
                    .collect::<std::collections::BTreeSet<_>>()
                    != mcp_status
                        .pending_confirmations
                        .iter()
                        .map(|r| &r.id)
                        .collect()
        });
        if services
            .answering
            .as_ref()
            .is_some_and(|id| !mcp_status.pending_confirmations.iter().any(|r| &r.id == id))
        {
            services.answering = None;
            changed = true;
        }
        let mcp_error = if mcp_status.state == mcp::ServerState::Failed
            && services.mcp_status.as_ref().is_none_or(|old| {
                old.state != mcp::ServerState::Failed || old.error != mcp_status.error
            }) {
            mcp_status.error.clone()
        } else {
            None
        };
        services.mcp_status = Some(mcp_status);
        if !services.tunnel_busy {
            match tunnel_status {
                Ok(status) => {
                    if services.tunnel_status.is_none() {
                        services.tunnel_id.update(cx, |field, cx| {
                            field.set_value(status.tunnel_id.clone(), w, cx)
                        });
                    }
                    changed |= services.tunnel_status.as_ref() != Some(&status);
                    services.tunnel_status = Some(status);
                    changed |= services.tunnel_error.take().is_some();
                }
                Err(error) => {
                    let message = error.localized();
                    changed |= services.tunnel_error.as_ref() != Some(&message);
                    services.tunnel_error = Some(message);
                }
            }
        }
        if let Some(error) = mcp_error {
            self.notify_error("settings.mcpAiAgents", &error, cx);
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn toggle_telemetry(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.services.telemetry_busy || self.config_error {
            return;
        }
        self.config.telemetry_enabled = enabled;
        self.save_preferences(cx);
        self.services.telemetry_busy = true;
        let backend = self.services.backend.clone();
        let task = self.runtime.spawn(async move {
            let _operation = backend.telemetry_operations.lock().await;
            if enabled {
                telemetry::send().await;
                None
            } else {
                Some(match telemetry::delete().await {
                    Ok(404) => "settings.telemetryNotFound".to_owned(),
                    Ok(200..=299) => "settings.telemetryDeleted".to_owned(),
                    Ok(status) => yassh_gpui::i18n::t(
                        "settings.telemetryDeleteFailed",
                        &[("status", &status.to_string())],
                    ),
                    Err(_) => "settings.telemetryDeleteError".to_owned(),
                })
            }
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |this, cx| {
                this.services.telemetry_busy = false;
                match result {
                    Ok(Some(message))
                        if message == "settings.telemetryDeleted"
                            || message == "settings.telemetryNotFound" =>
                    {
                        this.notify_success(&message, cx)
                    }
                    Ok(Some(message)) => this.notify_error("settings.telemetry", &message, cx),
                    Err(_) => {
                        this.notify_error("settings.telemetry", "settings.telemetryDeleteError", cx)
                    }
                    Ok(None) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn toggle_mcp(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.services.mcp_busy || self.config_error {
            return;
        }
        self.config.mcp_enabled = enabled;
        self.save_preferences(cx);
        self.services.mcp_busy = true;
        let backend = self.services.backend.clone();
        let task = self.runtime.spawn(async move {
            backend.sync_mcp().await;
            mcp::status(&backend.mcp).await
        });
        cx.spawn(async move |view, cx| {
            let status = task.await.ok();
            let _ = view.update(cx, |this, cx| {
                this.services.mcp_status = status;
                this.services.mcp_busy = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn change_mcp_access(&mut self, id: String, allowed: bool, cx: &mut Context<Self>) {
        if self.config_error {
            return;
        }
        self.config
            .mcp_allowed_server_ids
            .retain(|entry| entry != &id);
        if allowed {
            self.config.mcp_allowed_server_ids.push(id.clone());
        }
        self.save_preferences(cx);
        if !allowed {
            let mcp = self.services.backend.mcp.clone();
            self.runtime.spawn(async move {
                mcp::revoke_by_server_id(&mcp, &id).await;
            });
        }
        cx.notify();
    }

    pub(super) fn save_tunnel(
        &mut self,
        enabled: Option<bool>,
        auto_start: Option<bool>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.services.tunnel_busy {
            return;
        }
        let Some(status) = self.services.tunnel_status.as_ref() else {
            return;
        };
        let toggle_only = enabled.is_some() || auto_start.is_some();
        let tunnel_id = if toggle_only {
            status.tunnel_id.clone()
        } else {
            self.services.tunnel_id.read(cx).value().trim().to_owned()
        };
        let key = if toggle_only {
            String::new()
        } else {
            self.services.tunnel_key.read(cx).value().trim().to_owned()
        };
        let enabled = enabled.unwrap_or(status.enabled);
        let auto_start = auto_start.unwrap_or(status.auto_start);
        self.services.tunnel_busy = true;
        self.services.tunnel_save_error = None;
        let backend = self.services.backend.clone();
        let task = self.runtime.spawn(async move {
            tunnel::save_profile(
                &backend.host,
                &backend.tunnel,
                &backend.mcp,
                tunnel_id,
                key,
                enabled,
                auto_start,
                false,
            )
            .await
        });
        cx.spawn_in(w, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, w, cx| {
                let services = &mut this.services;
                services.tunnel_busy = false;
                match result {
                    Ok(Ok(status)) => {
                        if !toggle_only {
                            services.tunnel_id.update(cx, |field, cx| {
                                field.set_value(status.tunnel_id.clone(), w, cx)
                            });
                            services
                                .tunnel_key
                                .update(cx, |field, cx| field.set_value("", w, cx));
                            services.replacing_key = false;
                        }
                        services.tunnel_status = Some(status);
                    }
                    Ok(Err(err)) => {
                        let error = err.localized();
                        services.tunnel_save_error = Some(error.clone());
                        this.notify_error("openAiTunnel.title", &error, cx);
                    }
                    Err(_) => {
                        services.tunnel_save_error = Some("openAiTunnel.saveError".into());
                        this.notify_error("openAiTunnel.title", "openAiTunnel.saveError", cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn mcp_confirmation_button(
        &self,
        request: &mcp::ConfirmationRequest,
        approved: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let busy = self.services.answering.is_some();
        let id = request.id.clone();
        self.button(
            SharedString::from(format!("mcp-confirm-{id}-{approved}")),
            self.t(if approved {
                "common.confirm"
            } else {
                "common.cancel"
            }),
            approved,
        )
        .when(busy, |d| d.opacity(0.5).cursor_default())
        .when(!busy, |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                if this.services.answering.is_some() {
                    return;
                }
                this.services.answering = Some(id.clone());
                let backend = this.services.backend.clone();
                let id = id.clone();
                this.runtime.spawn(async move {
                    mcp::confirm_command(&backend.host, &backend.mcp, &id, approved).await;
                });
                cx.notify();
            }))
        })
    }

    pub(super) fn mcp_confirmation(&self, cx: &Context<Self>) -> Option<Div> {
        let requests = &self.services.mcp_status.as_ref()?.pending_confirmations;
        let active_id = match self.page {
            Page::Remote(tab) if self.config.mcp_enabled => self
                .mcp_tabs
                .get(&tab)
                .and_then(|mcp| mcp.server.id.as_ref()),
            _ => None,
        };
        let request = requests
            .iter()
            .filter(|request| Some(&request.connection_id) != active_id)
            .min_by_key(|request| &request.id)?;
        let p = self.ui.palette();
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
                                    .child(self.t("mcp.requireConfirmation")),
                            )
                            .child(
                                div()
                                    .text_color(rgb(p.muted))
                                    .child(request.server_name.clone()),
                            )
                            .child(
                                self.surface()
                                    .p(px(12.))
                                    .max_h(px(240.))
                                    .overflow_y_scrollbar()
                                    .id("mcp-confirm-command")
                                    .child(request.command.clone()),
                            )
                            .child(
                                row()
                                    .justify_end()
                                    .gap(px(8.))
                                    .child(self.mcp_confirmation_button(request, false, cx))
                                    .child(self.mcp_confirmation_button(request, true, cx)),
                            ),
                    ),
                ),
        )
    }
}
