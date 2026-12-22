use super::*;

impl Client {
    // Активный MCP-сервер GPUI используется также транспортом Secure MCP Tunnel.
    pub(super) fn mcp_settings(&self, cx: &Context<Self>) -> Div {
        let c = &self.config;
        let p = self.ui.palette();
        let hint = |key| {
            div()
                .text_size(px(self.font() - 1.))
                .text_color(rgb(p.muted))
                .child(self.t(key))
        };
        let title = |key| div().font_weight(FontWeight::SEMIBOLD).child(self.t(key));
        let section = || {
            column()
                .py(px(18.))
                .gap(px(12.))
                .border_b_1()
                .border_color(rgba(p.border))
        };
        let setting = |label, desc, value: String| {
            section().child(
                row()
                    .gap(px(24.))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(title(label))
                            .child(hint(desc)),
                    )
                    .child(
                        self.surface()
                            .w(px(220.))
                            .px(px(12.))
                            .py(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().truncate().flex_1().child(value))
                            .child(icon("chevron-down", 16.)),
                    ),
            )
        };
        let all = c.mcp_listen_address == "0.0.0.0";
        let ask = c.mcp_dangerous_command_mode != "allow";
        let address = self.t(if all {
            "mcp.listenAddressAll"
        } else {
            "mcp.listenAddressLocal"
        });
        let current_port = c.mcp_port.to_string();
        let mut ports = vec![3000, 3001, 3002, 8080, 8081, 9000];
        if !ports.contains(&c.mcp_port) {
            ports.push(c.mcp_port);
        }
        let ports = ports
            .into_iter()
            .map(|port| (port.to_string(), port.to_string()))
            .collect();
        let mut panel = div()
            .child(
                section().child(
                    row()
                        .gap(px(24.))
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .gap(px(4.))
                                .child(title("mcp.serverPort"))
                                .child(hint("mcp.serverPortDesc")),
                        )
                        .child(self.select(
                            "mcp-port",
                            220.,
                            &current_port,
                            ports,
                            cx,
                            |this, value, _, cx| {
                                if let Ok(port) = value.parse::<u16>() {
                                    if !this.services.mcp_busy {
                                        this.config.mcp_port = port;
                                        this.toggle_mcp(this.config.mcp_enabled, cx);
                                    }
                                }
                            },
                        )),
                ),
            )
            .child(
                setting(
                    "mcp.listenAddress",
                    "mcp.listenAddressDesc",
                    format!("{} — {address}", c.mcp_listen_address),
                )
                .when(all, |d| {
                    d.child(hint("mcp.listenAddressWarning").text_color(rgb(0xe4a11b)))
                }),
            )
            .child(setting(
                "mcp.requireConfirmation",
                "mcp.requireConfirmationDesc",
                self.t(if ask {
                    "mcp.dangerModeAsk"
                } else {
                    "mcp.dangerModeAllow"
                }),
            ));
        if ask {
            panel = panel.child(
                section()
                    .child(title("mcp.dangerListTitle"))
                    .child(hint("mcp.dangerListDesc"))
                    .child(self.danger_rules(cx)),
            );
        }
        let mut formats = self.surface().p(px(3.)).flex().flex_wrap().gap(px(4.));
        let mut description = "mcp.clientConfigClaude";
        for (i, (label, key)) in [
            ("Claude Code", "mcp.clientConfigClaude"),
            ("Codex", "mcp.clientConfigCodex"),
            ("OpenCode", "mcp.clientConfigOpenCode"),
            ("JSON", "mcp.clientConfigJson"),
            ("HTTP", "mcp.clientConfigHttp"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.settings_state.format == i;
            if active {
                description = key;
            }
            let hover = p.hover;
            formats = formats.child(
                div()
                    .id(("format", i))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(rgb(hover)).border_1().border_color(rgba(p.border))
                    })
                    .hover(move |d| d.bg(rgb(hover)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_state.format = i;
                        cx.notify();
                    })),
            );
        }
        panel = panel.child(
            section()
                .child(
                    row()
                        .gap(px(8.))
                        .flex_wrap()
                        .justify_between()
                        .child(title("mcp.clientConfigTitle"))
                        .child(formats),
                )
                .child(hint(description)),
        );
        let mut servers = column()
            .gap(px(10.))
            .py(px(18.))
            .child(title("mcp.allowedServersListTitle"));
        let mut count = 0usize;
        for server in &c.favorites {
            let Some(id) = &server.id else {
                continue;
            };
            let allowed = c.mcp_allowed_server_ids.contains(id);
            let name = if server.name.is_empty() {
                &server.host
            } else {
                &server.name
            };
            servers = servers.child(
                self.surface()
                    .flex()
                    .gap(px(10.))
                    .p(px(12.))
                    .items_center()
                    .when_some(server.os_pretty_name.as_deref(), |d, os| {
                        d.child(os_icon(os, 26.))
                    })
                    .when(server.os_pretty_name.is_none(), |d| {
                        d.child(icon("server", 16.))
                    })
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.clone()),
                            )
                            .child(div().truncate().text_color(rgb(p.muted)).child(format!(
                                "{}@{}:{}",
                                server.user,
                                server.host,
                                server.effective_port()
                            ))),
                    )
                    .child(
                        self.button(
                            ("access", count),
                            self.t(if allowed {
                                "mcp.closeAccess"
                            } else {
                                "mcp.grantAccess"
                            }),
                            false,
                        )
                        .when(allowed, |d| d.text_color(rgb(0xef4444)))
                        .on_click(cx.listener({
                            let id = id.clone();
                            move |this, _, _, cx| this.change_mcp_access(id.clone(), !allowed, cx)
                        })),
                    ),
            );
            count += 1;
        }
        panel.child(servers.when(count == 0, |d| d.child(hint("mcp.noServersToGrant"))))
    }

    fn danger_rules(&self, cx: &Context<Self>) -> Div {
        let p = self.ui.palette();
        let query = self
            .settings_state
            .filter
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let mut rules = self.surface().overflow_hidden().child(
            row()
                .p(px(10.))
                .gap(px(8.))
                .flex_wrap()
                .child(icon("search", 14.))
                .child(
                    div()
                        .min_w(px(130.))
                        .flex_1()
                        .child(Input::new(&self.settings_state.filter).appearance(false)),
                )
                .children(["mcp.dangerEnableAll", "mcp.dangerDisableAll"].map(|k| {
                    self.button(k, self.t(k), false)
                        .opacity(0.5)
                        .cursor_default()
                })),
        );
        let mut found = false;
        for (i, cat) in yassh_gpui::mcp_danger::categories().into_iter().enumerate() {
            let label = self.t(&format!("mcp.dangerCategory.{}", cat.id));
            let full = label.to_lowercase().contains(&query);
            let cmds: Vec<_> = cat
                .commands
                .iter()
                .filter(|s| full || s.to_lowercase().contains(&query))
                .collect();
            if cmds.is_empty() {
                continue;
            }
            found = true;
            let expanded = self.settings_state.danger_expanded == Some(i) || !query.is_empty();
            let mut line = row()
                .gap(px(8.))
                .px(px(12.))
                .py(px(10.))
                .flex_wrap()
                .border_t_1()
                .border_color(rgba(p.border))
                .id(("rule", i))
                .cursor_pointer()
                .child(icon(
                    if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    14.,
                ))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_state.danger_expanded = (!expanded).then_some(i);
                    cx.notify();
                }));
            for cmd in cmds.iter().take(if expanded { cmds.len() } else { 3 }) {
                line = line.child(
                    div()
                        .bg(rgb(p.hover))
                        .rounded(px(4.))
                        .px(px(6.))
                        .py(px(3.))
                        .text_size(px(self.font() - 2.))
                        .when(
                            self.config.mcp_disabled_danger_commands.contains(cmd),
                            |d| d.opacity(0.45),
                        )
                        .child((*cmd).clone()),
                );
            }
            if !expanded && cmds.len() > 3 {
                line = line.child(format!("+{}", cmds.len() - 3));
            }
            rules = rules.child(line);
        }
        rules.when(!found, |d| {
            d.child(div().p(px(12.)).child(self.t("mcp.dangerNoResults")))
        })
    }
}
