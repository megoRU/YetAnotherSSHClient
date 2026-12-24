use super::*;
use std::{collections::HashSet, time::Duration};
use yassh_gpui::{config::SshConfig, mcp};

mod activity;

pub(super) struct McpTab {
    pub server: SshConfig,
    pub log_revision: Option<u64>,
    actions: Vec<activity::Action>,
    expanded: HashSet<String>,
    copied: Option<Task<()>>,
}

impl Client {
    pub(super) fn open_mcp_tab(&mut self, mut server: SshConfig, cx: &mut Context<Self>) {
        if let Some(index) = self.config.favorites.iter().position(|favorite| {
            if let Some(id) = &server.id {
                favorite.id.as_ref() == Some(id)
            } else {
                catalog::same_server(favorite, &server)
            }
        }) {
            if self.config.favorites[index].id.is_none()
                && !self.edit_catalog(
                    |config| config.favorites[index].id = Some(yassh_gpui::paths::new_uuid()),
                    cx,
                )
            {
                return;
            }
            server = self.config.favorites[index].clone();
        }
        if let Some((&tab, _)) = self.mcp_tabs.iter().find(|(_, mcp)| {
            if let Some(id) = &server.id {
                mcp.server.id.as_ref() == Some(id)
            } else {
                catalog::same_server(&mcp.server, &server)
            }
        }) {
            self.page = Page::Remote(tab);
        } else {
            let tab = self.next_tab;
            self.next_tab += 1;
            self.mcp_tabs.insert(
                tab,
                McpTab {
                    server,
                    log_revision: None,
                    actions: Vec::new(),
                    expanded: HashSet::new(),
                    copied: None,
                },
            );
            self.page = Page::Remote(tab);
        }
        cx.notify();
    }

    fn copy_mcp_context(&mut self, tab: usize, cx: &mut Context<Self>) {
        let text = self
            .t("mcp.copyContextInstruction")
            .replace("{name}", self.mcp_tabs[&tab].server_name());
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.mcp_tabs.get_mut(&tab).unwrap().copied = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = view.update(cx, |this, cx| {
                if let Some(mcp) = this.mcp_tabs.get_mut(&tab) {
                    mcp.copied = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

pub(super) fn connection_label(server: &SshConfig) -> String {
    if let Some(s3) = &server.s3 {
        format!("S3 {}/{}", server.host.trim_end_matches('/'), s3.bucket)
    } else {
        format!("{}@{}:{}", server.user, server.host, server.effective_port())
    }
}

impl McpTab {
    fn server_name(&self) -> &str {
        if self.server.name.is_empty() {
            &self.server.host
        } else {
            &self.server.name
        }
    }

    pub fn title(&self) -> String {
        let name = if self.server.s3.is_some() {
            self.server_name().to_owned()
        } else if self.server.name.is_empty() {
            format!("{}@{}", self.server.user, self.server.host)
        } else {
            self.server.name.clone()
        };
        format!("MCP: {name}")
    }

    pub fn view(&self, tab: usize, c: &Client, cx: &Context<Client>) -> Div {
        if !c.config.mcp_enabled {
            return self.disabled(c, cx);
        }
        let status = c.services.mcp_status.as_ref();
        let mut confirmations = status
            .into_iter()
            .flat_map(|status| {
                status
                    .pending_confirmations
                    .iter()
                    .filter(|request| self.server.id.as_ref() == Some(&request.connection_id))
            })
            .peekable();
        let pending = confirmations.peek().is_some();
        column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(self.header(tab, c, cx))
            .when(pending, |d| {
                d.child(
                    column()
                        .id(("mcp-confirmations", tab))
                        .flex_none()
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .px(px(24.))
                        .py(px(16.))
                        .bg(rgba(0xd9822b1f))
                        .border_b_1()
                        .border_color(rgba(0xd9822b4d))
                        .children(confirmations.map(|request| self.confirmation(request, c, cx))),
                )
            })
            .child(self.activity(tab, c, cx))
    }

    fn disabled(&self, c: &Client, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let disabled = c.services.mcp_busy || c.config_error;
        column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .items_center()
            .justify_center()
            .p(px(40.))
            .text_center()
            .child(
                center()
                    .size(px(64.))
                    .rounded(px(16.))
                    .mb(px(20.))
                    .bg(rgba(0xd9822b26))
                    .child(icon("triangle-alert", 32.).text_color(rgb(0xd9822b))),
            )
            .child(
                div()
                    .text_size(px(c.font() * 1.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(c.t("mcp.disabledTitle")),
            )
            .child(
                div()
                    .max_w(px(460.))
                    .mt(px(8.))
                    .mb(px(24.))
                    .text_color(rgb(p.muted))
                    .child(c.t("mcp.disabledDesc")),
            )
            .child(
                c.button("enable-mcp-from-tab", icon("power", 18.), true)
                    .h_auto()
                    .px(px(20.))
                    .py(px(10.))
                    .child(c.t("mcp.enableNow"))
                    .when(disabled, |d| d.opacity(0.5).cursor_default())
                    .when(!disabled, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.toggle_mcp(true, cx)))
                    }),
            )
    }

    fn header(&self, tab: usize, c: &Client, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let copied = self.copied.is_some();
        let server_id = self.server.id.clone().filter(|id| {
            !c.config_error
                && c.config
                    .favorites
                    .iter()
                    .any(|server| server.id.as_ref() == Some(id))
        });
        let allowed = server_id
            .as_ref()
            .is_some_and(|id| c.config.mcp_allowed_server_ids.contains(id));
        let access = if allowed {
            Client::button_with_colors(
                "mcp-tab-access",
                icon("power", 16.),
                rgb(0xef4444),
                rgb(0xffffff),
                rgb(0xdc2626).into(),
            )
            .child(c.t("mcp.closeAccess"))
            .font_weight(FontWeight::NORMAL)
        } else {
            c.button("mcp-tab-access", icon("check", 16.), true)
                .child(c.t("mcp.grantAccess"))
        }
        .h(px(36.))
        .px(px(16.))
        .gap(px(6.))
        .rounded(px(8.))
        .whitespace_nowrap();
        row()
            .flex_none()
            .flex_wrap()
            .justify_between()
            .gap(px(16.))
            .px(px(24.))
            .py(px(16.))
            .bg(rgb(p.surface))
            .border_b_1()
            .border_color(rgba(p.border))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .max_w_full()
                    .items_start()
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(c.font() * 1.05))
                            .child(self.server_name().to_owned()),
                    )
                    .child(
                        column()
                            .min_w_0()
                            .max_w_full()
                            .items_start()
                            .mt(px(4.))
                            .gap(px(6.))
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .text_color(rgb(p.muted))
                                    .child(connection_label(&self.server)),
                            )
                            .child(
                                c.button(
                                    "copy-mcp-context",
                                    icon(if copied { "check" } else { "copy" }, 13.),
                                    false,
                                )
                                .h_auto()
                                .px(px(8.))
                                .py(px(4.))
                                .gap(px(5.))
                                .text_size(px((c.font() - 2.).max(8.)))
                                .child(c.t(if copied {
                                    "common.copied"
                                } else {
                                    "mcp.copyServerForAi"
                                }))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.copy_mcp_context(tab, cx)
                                    }),
                                ),
                            ),
                    ),
            )
            .child(
                row()
                    .flex_shrink_1()
                    .min_w_0()
                    .max_w_full()
                    .gap(px(12.))
                    .child(self.agents(c))
                    .child(if let Some(id) = server_id {
                        access.on_click(cx.listener(move |this, _, _, cx| {
                            this.change_mcp_access(id.clone(), !allowed, cx);
                            if allowed {
                                this.close_remote(tab, cx);
                            }
                        }))
                    } else {
                        access.opacity(0.5).cursor_default()
                    }),
            )
    }

    fn agents(&self, c: &Client) -> AnyElement {
        let p = c.ui.palette();
        let mut agents = c
            .services
            .mcp_status
            .iter()
            .flat_map(|status| &status.agents)
            .filter(|agent| !agent.name.contains("mcp-remote-fallback-test"))
            .collect::<Vec<_>>();
        agents.sort_by_key(|agent| std::cmp::Reverse(agent.last_seen));
        let mut seen = HashSet::new();
        let mut agents = agents
            .into_iter()
            .filter(|agent| {
                seen.insert((&agent.name, agent.version.as_deref().unwrap_or_default()))
            })
            .take(3)
            .peekable();
        let badge = || {
            row()
                .flex_none()
                .h(px(36.))
                .gap(px(6.))
                .px(px(10.))
                .whitespace_nowrap()
                .rounded(px(6.))
                .border_1()
                .border_color(rgba(p.border))
                .bg(rgb(p.hover))
        };
        if agents.peek().is_none() {
            return badge()
                .px(px(12.))
                .text_color(rgb(p.muted))
                .child(c.t("mcp.waitingForAgent"))
                .into_any_element();
        }
        row()
            .id("mcp-agents")
            .gap(px(6.))
            .min_w_0()
            .max_w_full()
            .py(px(2.))
            .overflow_x_scroll()
            .children(agents.map(|agent| {
                let name = agent.name.split('(').next().unwrap_or_default().trim();
                badge()
                    .child(
                        div()
                            .flex_none()
                            .size(px(6.))
                            .rounded_full()
                            .bg(rgb(0x2ea44f)),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child(name.to_owned()))
                    .when_some(agent.version.as_ref().filter(|v| !v.is_empty()), |d, v| {
                        d.child(div().text_color(rgb(p.muted)).child(format!("v{v}")))
                    })
            }))
            .into_any_element()
    }

    fn confirmation(
        &self,
        request: &mcp::ConfirmationRequest,
        c: &Client,
        cx: &Context<Client>,
    ) -> Div {
        let p = c.ui.palette();
        row()
            .flex_none()
            .gap(px(16.))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap(px(12.))
                    .child(icon("shield", 20.).text_color(rgb(0xd9822b)))
                    .child(
                        column()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px((c.font() - 2.).max(8.)))
                                    .child(c.t("mcp.commandApprovalRequired")),
                            )
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(4.))
                                    .rounded(px(4.))
                                    .bg(rgb(p.hover))
                                    .font_family("JetBrains Mono")
                                    .truncate()
                                    .child(request.command.clone()),
                            ),
                    ),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .children([true, false].map(|approved| {
                        c.mcp_confirmation_button(request, approved, cx)
                            .h_auto()
                            .px(px(14.))
                            .py(px(6.))
                    })),
            )
    }
}
