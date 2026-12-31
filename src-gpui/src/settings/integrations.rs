use super::*;
use serde_json::json;
use yassh_gpui::{mcp, mcp_danger};

const MCP_NAME: &str = "yassh-ssh-bridge";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum McpClientFormat {
    Claude,
    Codex,
    OpenCode,
    Json,
    Http,
}

impl McpClientFormat {
    const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::OpenCode,
        Self::Json,
        Self::Http,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Json => "JSON",
            Self::Http => "HTTP",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Claude if cfg!(windows) => "mcp.clientConfigClaudeWindows",
            Self::Claude => "mcp.clientConfigClaude",
            Self::Codex => "mcp.clientConfigCodex",
            Self::OpenCode => "mcp.clientConfigOpenCode",
            Self::Json => "mcp.clientConfigJson",
            Self::Http => "mcp.clientConfigHttp",
        }
    }

    fn config(self, executable: Option<&str>, port: u16, token: Option<&str>) -> Option<String> {
        if self == Self::Http {
            let bearer = format!("Bearer {}", token.unwrap_or("••••••••"));
            return serde_json::to_string_pretty(&json!({
                "mcpServers": { MCP_NAME: {
                    "type": "http",
                    "url": format!("http://127.0.0.1:{port}/mcp"),
                    "headers": { "Authorization": bearer },
                }}
            }))
            .ok();
        }

        let executable = executable?;
        match self {
            Self::Claude => {
                let separator = if token.is_none() { "\n" } else { " " };
                let executable = executable.replace('\'', if cfg!(windows) { "''" } else { "'\\''" });
                Some(format!("claude mcp add --scope user {MCP_NAME}{separator}-- '{executable}' mcp"))
            }
            Self::Codex => Some(format!(
                "[mcp_servers.{MCP_NAME}]\ncommand = {}\nargs = [\"mcp\"]",
                json!(executable)
            )),
            Self::OpenCode => serde_json::to_string_pretty(&json!({
                "mcp": { "servers": { MCP_NAME: { "type": "local", "command": [executable, "mcp"] } } }
            }))
            .ok(),
            Self::Json => serde_json::to_string_pretty(&json!({
                "mcpServers": { MCP_NAME: { "command": executable, "args": ["mcp"] } }
            }))
            .ok(),
            Self::Http => None,
        }
    }
}

impl Client {
    fn mcp_hint(&self, key: &str) -> Div {
        div()
            .text_size(px(self.small_font(1.)))
            .line_height(relative(1.4))
            .text_color(rgb(self.ui.palette().muted))
            .child(self.t(key))
    }

    fn mcp_title(&self, key: &str) -> Div {
        div().font_weight(FontWeight::SEMIBOLD).child(self.t(key))
    }

    fn mcp_setting_row(&self, label: &str, description: &str, control: impl IntoElement) -> Div {
        row()
            .gap(px(24.))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(self.mcp_title(label))
                    .child(self.mcp_hint(description)),
            )
            .child(control)
    }

    pub(super) fn mcp_settings(&self, cx: &Context<Self>) -> Div {
        let c = &self.config;
        let p = self.ui.palette();
        let section = || {
            column()
                .py(px(18.))
                .gap(px(12.))
                .border_b_1()
                .border_color(rgba(p.border))
        };
        let disabled = self.services.mcp_busy || self.config_error;
        let current_port = c.mcp_port.to_string();
        let mut ports = vec![3000, 3001, 3002, 8080, 8081, 9000];
        if !ports.contains(&c.mcp_port) {
            ports.push(c.mcp_port);
        }
        let ports = ports
            .into_iter()
            .map(|port| (port.to_string(), port.to_string()))
            .collect();
        let mut panel = column().child(
            section().child(
                self.mcp_setting_row(
                    "mcp.serverPort",
                    "mcp.serverPortDesc",
                    self.select(
                        "mcp-port",
                        220.,
                        &current_port,
                        ports,
                        cx,
                        |this, value, _, cx| {
                            if let Ok(port) = value.parse::<u16>()
                                && port != this.config.mcp_port
                                && !this.services.mcp_busy
                                && !this.config_error
                            {
                                this.config.mcp_port = port;
                                this.toggle_mcp(this.config.mcp_enabled, cx);
                            }
                        },
                    )
                    .disabled(disabled),
                ),
            ),
        );

        if self
            .services
            .mcp_status
            .as_ref()
            .is_some_and(|s| s.state == mcp::ServerState::Failed)
        {
            return panel;
        }

        let local = config::DEFAULT_MCP_LISTEN_ADDRESS;
        let all = config::MCP_LISTEN_ADDRESS_ALL;
        let addresses = [
            (local, "mcp.listenAddressLocal"),
            (all, "mcp.listenAddressAll"),
        ]
        .map(|(address, key)| (address.to_owned(), format!("{address} — {}", self.t(key))))
        .to_vec();
        let modes = [
            ("ask", "mcp.dangerModeAsk"),
            ("allow", "mcp.dangerModeAllow"),
        ]
        .map(|(value, key)| (value.to_owned(), self.t(key)))
        .to_vec();
        panel = panel
            .child(
                section()
                    .child(
                        self.mcp_setting_row(
                            "mcp.listenAddress",
                            "mcp.listenAddressDesc",
                            self.select(
                                "mcp-address",
                                220.,
                                &c.mcp_listen_address,
                                addresses,
                                cx,
                                |this, value, _, cx| {
                                    if !this.services.mcp_busy
                                        && !this.config_error
                                        && value != this.config.mcp_listen_address
                                    {
                                        this.config.mcp_listen_address = value;
                                        this.toggle_mcp(this.config.mcp_enabled, cx);
                                    }
                                },
                            )
                            .disabled(disabled),
                        ),
                    )
                    .when(c.mcp_listen_address == all, |d| {
                        d.child(
                            row()
                                .items_start()
                                .gap(px(8.))
                                .child(
                                    icon("shield-alert", 16.)
                                        .mt(px(2.))
                                        .text_color(rgb(p.muted)),
                                )
                                .child(
                                    self.mcp_hint("mcp.listenAddressWarning").flex_1().min_w_0(),
                                ),
                        )
                    }),
            )
            .child(
                section().child(
                    self.mcp_setting_row(
                        "mcp.requireConfirmation",
                        "mcp.requireConfirmationDesc",
                        self.select(
                            "mcp-danger-mode",
                            220.,
                            &c.mcp_dangerous_command_mode,
                            modes,
                            cx,
                            |this, value, _, cx| {
                                if !this.config_error
                                    && value != this.config.mcp_dangerous_command_mode
                                {
                                    this.config.mcp_dangerous_command_mode = value;
                                    this.save_preferences(cx);
                                }
                            },
                        )
                        .disabled(self.config_error),
                    ),
                ),
            );
        if c.mcp_dangerous_command_mode == "ask" {
            panel = panel.child(
                section()
                    .child(
                        column()
                            .gap(px(4.))
                            .child(self.mcp_title("mcp.dangerListTitle"))
                            .child(self.mcp_hint("mcp.dangerListDesc")),
                    )
                    .child(self.danger_rules(cx)),
            );
        }
        panel
            .child(section().child(self.mcp_client_config(cx)))
            .child(self.mcp_server_access(cx))
    }

    fn mcp_client_config(&self, cx: &Context<Self>) -> Div {
        let p = self.ui.palette();
        let (hover, text) = (rgb(p.hover), rgb(p.text));
        let format = self.settings_state.format;
        let copied = self.settings_state.copied_format == Some(format);
        let executable = self
            .services
            .mcp_status
            .as_ref()
            .and_then(|s| s.executable.as_deref());
        let port = self.config.mcp_port;
        let preview = format.config(executable, port, None);
        let formats = self
            .surface()
            .p(px(3.))
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .children(McpClientFormat::ALL.into_iter().map(|tab| {
                div()
                    .id(tab.label())
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .cursor_pointer()
                    .when(tab != format, |d| d.text_color(rgb(p.muted)))
                    .when(tab == format, |d| {
                        d.bg(rgb(p.hover)).border_color(rgba(p.border))
                    })
                    .hover(move |d| d.bg(hover).text_color(text))
                    .child(tab.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_state.format = tab;
                        cx.notify();
                    }))
            }));

        let copy = self
            .button(
                "mcp-copy",
                icon(if copied { "check" } else { "copy" }, 15.),
                false,
            )
            .h(px(self.font() * 1.5 + 6.))
            .px(px(8.))
            .gap(px(7.))
            .child(self.t(if copied {
                "common.copied"
            } else {
                "common.copy"
            }))
            .when(preview.is_none(), |d| d.opacity(0.5).cursor_default())
            .when(preview.is_some(), |d| {
                d.role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|d| d.border_2().border_color(rgb(p.text)))
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_mcp_config(format, cx)))
            });

        column()
            .gap(px(12.))
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(self.mcp_title("mcp.clientConfigTitle"))
                    .child(formats),
            )
            .child(
                self.surface()
                    .flex()
                    .items_start()
                    .p(px(8.))
                    .gap(px(10.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .py(px(4.))
                            .px(px(6.))
                            .text_size(px(self.small_font(1.)))
                            .font_family(self.config.terminal_font_name.clone())
                            .children(preview),
                    )
                    .child(copy),
            )
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(self.mcp_hint(format.hint()).flex_1().min_w_0())
                    .when(format == McpClientFormat::Http, |d| {
                        d.child(
                            self.button("mcp-reset-token", icon("key-round", 15.), false)
                                .role(Role::Button)
                                .focusable()
                                .tab_stop(true)
                                .focus_visible(|d| d.border_2().border_color(rgb(p.text)))
                                .child(self.t("mcp.resetToken"))
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_mcp_reset(cx))),
                        )
                    }),
            )
    }

    fn copy_mcp_config(&mut self, format: McpClientFormat, cx: &mut Context<Self>) {
        let executable = self
            .services
            .mcp_status
            .as_ref()
            .and_then(|s| s.executable.as_deref());
        let token = &self.config.mcp_token;
        let settings = format.config(executable, self.config.mcp_port, Some(token));
        if let Some(settings) = settings
            && (format == McpClientFormat::Http
                || preferences::State::store_mcp_token(token).is_ok())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(settings));
            self.settings_state.copied_format = Some(format);
            self.settings_state.copy_reset = Some(cx.spawn(async move |client, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let _ = client.update(cx, |this, cx| {
                    this.settings_state.copied_format = None;
                    cx.notify();
                });
            }));
        } else {
            self.notify_error("mcp.clientConfigTitle", "mcp.clientConfigCopyError", cx);
        }
        cx.notify();
    }

    fn confirm_mcp_reset(&mut self, cx: &mut Context<Self>) {
        let prompt = self.confirm_notification(
            "mcp.resetConfirm",
            self.t("mcp.resetWarning"),
            "mcp.regenerate",
            notifications::NotificationKind::Info,
            cx,
        );
        cx.spawn(async move |client, cx| {
            if prompt.await == Ok(true) {
                let _ = client.update(cx, Self::reset_mcp_token);
            }
        }).detach();
    }

    fn reset_mcp_token(&mut self, cx: &mut Context<Self>) {
        let token = mcp::new_token().and_then(|token| {
            preferences::State::store_mcp_token(&token)?;
            Ok(token)
        });
        let notice = match token {
            Ok(token) => {
                self.config.mcp_token = token.clone();
                config::update_runtime_config(|config| config.mcp_token = token);
                self.settings_state.copied_format = None;
                "mcp.tokenRegenerated"
            }
            Err(_) => "gpui.mcpTokenSaveError",
        };
        if notice == "mcp.tokenRegenerated" {
            self.notify_success("mcp.resetDone", cx);
        } else {
            self.notify_error("common.error", notice, cx);
        }
        cx.notify();
    }

    fn mcp_server_access(&self, cx: &Context<Self>) -> Div {
        let p = self.ui.palette();
        let servers: Vec<_> = self
            .config
            .favorites
            .iter()
            .filter_map(|server| Some((server, server.id.as_ref()?)))
            .collect();
        let panel = column()
            .gap(px(12.))
            .py(px(18.))
            .child(self.mcp_title("mcp.allowedServersListTitle"));
        if servers.is_empty() {
            return panel.child(
                self.surface()
                    .p(px(16.))
                    .child(self.mcp_hint("mcp.noServersToGrant")),
            );
        }

        let columns = servers.len().min(3);
        panel.child(
            div()
                .grid()
                .grid_cols(columns as u16)
                .gap(px(10.))
                .when(columns < 3, |d| d.max_w(px(columns as f32 * 330. - 10.)))
                .children(servers.into_iter().map(|(server, id)| {
                    let allowed = self.config.mcp_allowed_server_ids.contains(id);
                    let button_id = SharedString::from(format!("mcp-access-{id}"));
                    let glyph = icon(if allowed { "power" } else { "lock-open" }, 14.);
                    let access_button = if allowed {
                        Self::button_with_colors(
                            button_id,
                            glyph,
                            rgb(0xdc2626),
                            rgb(0xffffff),
                            rgb(0xb91c1c).into(),
                        )
                    } else {
                        self.button(button_id, glyph, false)
                    };
                    let name = if server.name.is_empty() {
                        &server.host
                    } else {
                        &server.name
                    };
                    let logo = if server.s3.is_some() {
                        icon("box", 26.).text_color(rgb(p.accent)).into_any_element()
                    } else if let Some(os) = server.os_pretty_name.as_deref() {
                        os_icon(os, 26.).into_any_element()
                    } else {
                        center()
                            .size(px(26.))
                            .child(icon("server", 16.).text_color(rgb(p.muted)))
                            .into_any_element()
                    };
                    self.surface()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .px(px(12.))
                        .py(px(10.))
                        .gap(px(10.))
                        .child(
                            row().gap(px(10.)).min_w_0().child(logo).child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(name.clone()),
                                    )
                                    .child(div().truncate().text_color(rgb(p.muted)).child(
                                        crate::mcp_tab::connection_label(server),
                                    )),
                            ),
                        )
                        .child(
                            access_button
                                .min_w_0()
                                .h(px(30.))
                                .px(px(10.))
                                .gap(px(6.))
                                .rounded(px(6.))
                                .child(div().min_w_0().truncate().child(self.t(if allowed {
                                    "mcp.closeAccess"
                                } else {
                                    "mcp.grantAccess"
                                })))
                                .on_click(cx.listener({
                                    let id = id.clone();
                                    move |this, _, _, cx| {
                                        this.change_mcp_access(id.clone(), !allowed, cx)
                                    }
                                })),
                        )
                })),
        )
    }

    fn change_danger_rules(&mut self, commands: &[String], enabled: bool, cx: &mut Context<Self>) {
        if self.config_error {
            return;
        }
        let disabled = &mut self.config.mcp_disabled_danger_commands;
        for command in commands {
            disabled.retain(|rule| rule != command);
            if !enabled {
                disabled.push(command.clone());
            }
        }
        self.save_preferences(cx);
        cx.notify();
    }

    fn danger_toolbar(&self, cx: &Context<Self>) -> Div {
        let height = px(self.font() * 1.5 + 12.);
        let mut search = self.text_input(&self.settings_state.filter, 5.);
        search.input = search
            .input
            .prefix(icon("search", 14.).text_color(rgba(0x94a3b8bf)))
            .px(px(9.))
            .gap(px(5.))
            .h(height);
        let actions = [
            ("mcp.dangerEnableAll", true),
            ("mcp.dangerDisableAll", false),
        ];
        row()
            .flex_wrap()
            .justify_end()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().flex_basis(px(220.)).child(search))
            .child(
                row()
                    .gap(px(6.))
                    .flex_wrap()
                    .justify_end()
                    .children(actions.map(|(key, enabled)| {
                        let (text, border, hover) = if enabled {
                            (0xcbd5e1, 0x94a3b84d, 0xffffff1f)
                        } else {
                            (0xfca5a5, 0xef444473, 0xef444429)
                        };
                        Self::button_with_colors(
                            key,
                            self.t(key),
                            rgba(0xffffff0f),
                            rgb(text),
                            rgba(hover).into(),
                        )
                        .font_weight(FontWeight::NORMAL)
                        .h(height)
                        .px(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgba(border))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let commands: Vec<_> = mcp_danger::categories()
                                .into_iter()
                                .flat_map(|category| category.commands)
                                .collect();
                            this.change_danger_rules(&commands, enabled, cx);
                        }))
                    })),
            )
    }

    fn danger_switch(&self, enabled: bool) -> Div {
        self.switch_track(enabled, true).cursor_pointer()
    }

    fn danger_preview(&self, commands: &[&String]) -> ContainerQuery {
        let disabled = &self.config.mcp_disabled_danger_commands;
        let chips = row()
            .size_full()
            .gap(px(5.))
            .overflow_hidden()
            .children(commands.iter().take(5).map(|command| {
                div()
                    .min_w_0()
                    .max_w(px(110.))
                    .truncate()
                    .font_family("JetBrains Mono")
                    .line_height(relative(1.6))
                    .px(px(7.))
                    .py(px(1.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgba(0x94a3b833))
                    .bg(rgba(0xffffff12))
                    .text_color(rgb(0xcbd5e1))
                    .when(disabled.contains(command), |d| {
                        d.bg(rgba(0xffffff08)).text_color(rgba(0x94a3b8a6))
                    })
                    .child((*command).clone())
            }))
            .when(commands.len() > 5, |d| {
                d.child(
                    div().flex_none().text_color(rgba(0x94a3b8d9)).child(
                        self.t("mcp.dangerMoreCommands")
                            .replace("{n}", &(commands.len() - 5).to_string()),
                    ),
                )
            });

        // На узкой панели оставляем место названию и переключателю.
        container_query(move |size, _, _| {
            div()
                .size_full()
                .when(size.width >= px(180.), |d| d.child(chips))
        })
        .flex_1()
        .min_w_0()
        .h(px(self.font() * 1.6 + 4.))
    }

    fn danger_command(&self, command: &str, first: bool, cx: &Context<Self>) -> Stateful<Div> {
        const LABEL_WIDTH: f32 = 110.;
        // Ширина символа JetBrains Mono — 0,6 em.
        let truncated = command.chars().count() as f32 * self.font() * 0.6 > LABEL_WIDTH;
        let command = command.to_owned();
        let enabled = !self.config.mcp_disabled_danger_commands.contains(&command);
        row()
            .id(SharedString::from(format!("mcp-rule-{command}")))
            .flex_none()
            .gap(px(12.))
            .pl(px(5.))
            .pr(px(6.))
            .py(px(6.))
            .when(!first, |d| d.border_t_1().border_color(rgba(0x94a3b814)))
            .hover(|d| d.bg(rgba(0xffffff0a)))
            .child(
                self.danger_switch(enabled)
                    .id("toggle-command")
                    .on_click(cx.listener({
                        let command = command.clone();
                        move |this, _, _, cx| {
                            this.change_danger_rules(std::slice::from_ref(&command), !enabled, cx)
                        }
                    })),
            )
            .child(
                div()
                    .id("command-name")
                    .min_w_0()
                    .max_w(px(LABEL_WIDTH))
                    .truncate()
                    .font_family("JetBrains Mono")
                    .text_color(rgb(0xdbe4f0))
                    .when(!enabled, |d| d.text_color(rgba(0x94a3b899)))
                    .when(truncated, |d| {
                        let command = command.clone();
                        d.tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(command.clone()).build(window, cx)
                        })
                    })
                    .child(command),
            )
    }

    fn danger_rules(&self, cx: &Context<Self>) -> Div {
        let state = &self.settings_state;
        let query = state.filter.read(cx).value().trim().to_lowercase();
        let searching = !query.is_empty();
        let mut rules = column();
        let mut found = false;
        for category in mcp_danger::categories() {
            let label = self.t(&format!("mcp.dangerCategory.{}", category.id));
            let full = label.to_lowercase().contains(&query);
            let visible: Vec<_> = category
                .commands
                .iter()
                .filter(|command| full || command.to_lowercase().contains(&query))
                .collect();
            if visible.is_empty() {
                continue;
            }
            let expanded = if searching {
                !state.danger_search_collapsed.contains(&category.id)
            } else {
                state.danger_expanded.contains(&category.id)
            };
            let disabled = &self.config.mcp_disabled_danger_commands;
            let enabled = category
                .commands
                .iter()
                .all(|command| !disabled.contains(command));
            let (glyph, color) = match category.id.as_str() {
                "fileDeletion" => ("trash-2", 0xef4444),
                "diskOperations" => ("hard-drive", 0x3b82f6),
                "firewall" => ("flame", 0xf97316),
                "userManagement" => ("users", 0xa855f7),
                "sshConfiguration" => ("key-round", 0x22c55e),
                "serviceManagement" => ("settings", 0x8b5cf6),
                "systemPower" => ("power", 0xef4444),
                "privilegeEscalation" => ("shield-alert", 0xeab308),
                "shellExecution" => ("activity", 0xec4899),
                "permissions" => ("lock", 0x06b6d4),
                "scheduledTasks" => ("clock", 0x14b8a6),
                "processes" => ("activity", 0xf59e0b),
                "containersIac" => ("box", 0x0ea5e9),
                _ => ("shield-alert", 0x94a3b8),
            };
            let id = category.id;
            let header =
                row()
                    .id(SharedString::from(format!("mcp-danger-category-{id}")))
                    .px(px(4.))
                    .py(px(5.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgba(0xffffff0d)))
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| {
                            let state = &mut this.settings_state;
                            let toggles = if searching {
                                &mut state.danger_search_collapsed
                            } else {
                                &mut state.danger_expanded
                            };
                            if !toggles.remove(&id) {
                                toggles.insert(id.clone());
                            }
                            cx.notify();
                        }
                    }))
                    .child(
                        center()
                            .size(px(24.))
                            .rounded(px(6.))
                            .bg(rgba((color << 8) | 0x26))
                            .child(icon(glyph, 14.).text_color(rgb(color))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_none()
                            .line_height(relative(1.6))
                            .px(px(6.))
                            .rounded_full()
                            .bg(rgba(0x94a3b829))
                            .text_color(rgb(0x94a3b8))
                            .child(category.commands.len().to_string()),
                    )
                    .when(!expanded, |d| d.child(self.danger_preview(&visible)))
                    .when(expanded, |d| d.child(div().flex_1()))
                    .child(self.danger_switch(enabled).id("toggle-category").on_click(
                        cx.listener({
                            let commands = category.commands.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.change_danger_rules(&commands, !enabled, cx);
                            }
                        }),
                    ));

            let row_height = (self.font() * 1.5).max(20.) + 12.;
            let height = (row_height + 1.) * visible.len() as f32 - 1.;
            let body = column().overflow_hidden().children(
                visible
                    .into_iter()
                    .enumerate()
                    .map(|(i, command)| self.danger_command(command, i == 0, cx)),
            );
            // Затухание без отскока за ~180 мс. При повторном клике движение
            // стрелки и списка продолжается с текущей позиции.
            let animation = SpringAnimation::new(SpringConfig::new(2704., 104., 1.)).to(expanded);
            rules = rules.child(
                column()
                    .flex_none()
                    .when(found, |d| d.border_t_1().border_color(rgba(0x94a3b81f)))
                    .with_spring(
                        SharedString::from(format!("mcp-danger-{id}")),
                        animation,
                        move |d, phase| {
                            let progress = phase.0.clamp(0., 1.);
                            let arrow =
                                center()
                                    .id("chevron")
                                    .size(px(24.))
                                    .rounded(px(5.))
                                    .text_color(rgba(0x94a3b8d9))
                                    .hover(|d| d.bg(rgba(0xffffff14)).text_color(rgb(0xe2e8f0)))
                                    .child(icon("chevron-down", 16.).transform(
                                        Transformation::rotate(percentage(progress * 0.5)),
                                    ));
                            d.child(header.child(arrow)).when(progress > 0., |d| {
                                d.child(
                                    body.when(progress < 1., |d| d.max_h(px(height * progress))),
                                )
                            })
                        },
                    ),
            );
            found = true;
        }

        column()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .gap(px(8.))
            .p(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgba(0x94a3b82e))
            .bg(rgb(0x0e1628))
            .text_color(rgb(0xe2e8f0))
            .child(self.danger_toolbar(cx))
            .child(rules.when(!found, |d| {
                d.child(
                    center()
                        .py(px(14.))
                        .px(px(8.))
                        .text_color(rgba(0x94a3b8cc))
                        .child(self.t("mcp.dangerNoResults")),
                )
            }))
    }
}
