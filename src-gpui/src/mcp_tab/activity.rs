use super::*;
use gpui_component::{Sizable, spinner::Spinner};
use mcp::{LogItem, LogStatus};
use serde_json::Value;
use std::collections::HashMap;

pub(super) struct Action {
    run_id: String,
    tool_name: Option<String>,
    command: Option<String>,
    args: Option<Value>,
    error: Option<String>,
    status: LogStatus,
    timestamp: u64,
    started_at: u64,
    result: Option<Outcome>,
}

struct Outcome {
    status: LogStatus,
    timestamp: u64,
    duration_ms: Option<u64>,
    stdout: Option<String>,
    stderr: Option<String>,
    exit_code: Option<i64>,
    error: Option<String>,
}

impl McpTab {
    pub fn update_logs(&mut self, revision: u64, logs: Vec<LogItem>) {
        let mut actions = HashMap::<String, Action>::new();
        for log in logs {
            match log {
                LogItem::ToolCall {
                    run_id,
                    tool_name,
                    command,
                    args,
                    error,
                    status,
                    timestamp,
                    started_at,
                    ..
                } => {
                    actions.insert(
                        run_id.clone(),
                        Action {
                            run_id,
                            tool_name,
                            command,
                            args,
                            error,
                            status,
                            timestamp,
                            started_at: started_at.unwrap_or(timestamp),
                            result: None,
                        },
                    );
                }
                LogItem::ToolResult {
                    run_id,
                    status,
                    timestamp,
                    duration_ms,
                    stdout,
                    stderr,
                    exit_code,
                    error,
                    ..
                } => {
                    if let Some(action) = actions.get_mut(&run_id) {
                        action.result = Some(Outcome {
                            status,
                            timestamp,
                            duration_ms,
                            stdout,
                            stderr,
                            exit_code,
                            error,
                        });
                    }
                }
                _ => {}
            }
        }
        self.expanded.retain(|id| actions.contains_key(id));
        self.actions = actions.into_values().collect();
        self.actions.sort_unstable_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| a.run_id.cmp(&b.run_id))
        });
        self.log_revision = Some(revision);
    }

    pub(super) fn activity(&self, tab: usize, c: &Client, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let count = self.actions.len();
        let word = if c.config.language == "en" {
            if count == 1 {
                "mcp.actionOne"
            } else {
                "mcp.actionMany"
            }
        } else {
            match (count % 10, count % 100) {
                (_, 11..=14) => "mcp.actionMany",
                (1, _) => "mcp.actionOne",
                (2..=4, _) => "mcp.actionFew",
                _ => "mcp.actionMany",
            }
        };
        column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .p(px(20.))
            .gap(px(16.))
            .child(
                row()
                    .flex_none()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        row()
                            .min_w_0()
                            .gap(px(8.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(c.font() * 1.1))
                            .child(icon("terminal", 18.).text_color(rgb(p.accent)))
                            .child(c.t("mcp.agentActivityLog")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(rgb(p.muted))
                            .child(format!("{count} {}", c.t(word))),
                    ),
            )
            .child(if self.actions.is_empty() {
                column()
                    .flex_1()
                    .min_h_0()
                    .mr(px(4.))
                    .justify_center()
                    .items_center()
                    .gap(px(12.))
                    .p(px(40.))
                    .rounded(px(12.))
                    .border_2()
                    .border_dashed()
                    .border_color(rgba(p.border))
                    .text_center()
                    .text_color(rgb(p.muted))
                    .child(div().opacity(0.5).child(icon("clock", 36.)))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(c.t("mcp.noLogYet")),
                    )
                    .child(div().max_w(px(360.)).child(c.t("mcp.noLogDesc")))
                    .into_any_element()
            } else {
                column()
                    .id(("mcp-activity", tab))
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scrollbar()
                    .pr(px(4.))
                    .gap(px(10.))
                    .children(
                        self.actions
                            .iter()
                            .map(|action| self.action_card(tab, action, c, cx)),
                    )
                    .into_any_element()
            })
    }

    fn action_card(&self, tab: usize, action: &Action, c: &Client, cx: &Context<Client>) -> Div {
        let run_id = &action.run_id;
        let (status, timestamp) = action
            .result
            .as_ref()
            .map_or((action.status, action.timestamp), |result| {
                (result.status, result.timestamp)
            });
        let p = c.ui.palette();
        let (glyph, color, label) = match status {
            LogStatus::Pending => ("clock", 0xd9822b, "mcp.timelineWaitingApproval"),
            LogStatus::Running | LogStatus::Approved => {
                ("loader-circle", p.accent, "mcp.timelineExecuting")
            }
            LogStatus::Success => ("circle-check", 0x2ea44f, "mcp.resultDone"),
            LogStatus::Cancelled => ("ban", 0xd9822b, "mcp.timelineRunCancelled"),
            LogStatus::Failed | LogStatus::Rejected => ("circle-x", 0xef4444, "mcp.resultFailed"),
        };
        let active = matches!(
            status,
            LogStatus::Pending | LogStatus::Running | LogStatus::Approved
        );
        let when = i64::try_from(timestamp)
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|time| {
                time.with_timezone(&chrono::Local)
                    .format("%H:%M:%S")
                    .to_string()
            })
            .unwrap_or_default();
        let (heading, preview, is_exec) = action.presentation(c, self.server.s3.is_some());
        let run = run_id.clone();
        let card = column()
            .flex_none()
            .w_full()
            .min_w_0()
            .rounded(px(10.))
            .border_1()
            .border_color(rgba(p.border))
            .bg(rgb(p.surface))
            .overflow_hidden()
            .child(
                row()
                    .flex_none()
                    .flex_wrap()
                    .gap(px(8.))
                    .px(px(14.))
                    .pt(px(12.))
                    .pb(px(4.))
                    .child(status_icon(glyph, 15., color))
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(heading),
                    )
                    .child(
                        div()
                            .flex_none()
                            .ml_auto()
                            .whitespace_nowrap()
                            .text_color(rgb(p.muted))
                            .child(when),
                    )
                    .when(active, |d| {
                        d.child(
                            action_control(
                                c,
                                SharedString::from(format!("mcp-cancel-{run}")),
                                "ban",
                                12.,
                                false,
                            )
                            .px(px(10.))
                            .py(px(3.))
                            .gap(px(5.))
                            .child(c.t("common.cancel"))
                            .on_click(cx.listener(
                                move |this, _, _, _| {
                                    let state = this.services.backend.mcp.clone();
                                    let id = run.clone();
                                    this.runtime
                                        .spawn(async move { mcp::cancel_run(&state, &id).await });
                                },
                            )),
                        )
                    }),
            )
            .when(!preview.is_empty(), |d| {
                d.child(
                    column()
                        .flex_none()
                        .min_w_0()
                        .mx(px(14.))
                        .mt(px(8.))
                        .mb(px(4.))
                        .child(CodeBlock {
                            id: SharedString::from(format!("mcp-preview-{tab}-{run_id}")),
                            text: if is_exec {
                                format!("$\u{a0}{preview}")
                            } else {
                                preview
                            },
                            prompt_color: is_exec.then_some(rgb(p.muted).into()),
                            background: rgb(p.hover),
                            border: None,
                            max_height: 180.,
                            padding_y: 8.,
                        }),
                )
            });

        let footer = column()
            .flex_none()
            .min_w_0()
            .px(px(14.))
            .pt(px(4.))
            .pb(px(12.));
        if active {
            let mut caption = c.t(label);
            if status != LogStatus::Pending {
                let elapsed = chrono::Utc::now().timestamp_millis().max(0) as u64;
                caption.push_str(&format!(
                    " · {}",
                    format_duration(elapsed.saturating_sub(action.started_at), c)
                ));
            }
            return card.child(
                footer.child(
                    row()
                        .gap(px(5.))
                        .text_color(rgb(color))
                        .child(status_icon(glyph, 13., color))
                        .child(caption),
                ),
            );
        }
        let result = action.result.as_ref();
        let stdout = result.and_then(|r| r.stdout.as_deref()).unwrap_or_default();
        let stderr = result.and_then(|r| r.stderr.as_deref()).unwrap_or_default();
        let lines = stdout
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count()
            .max(
                stderr
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count(),
            );
        let has_output = lines > 0 && status != LogStatus::Cancelled;
        let expanded = has_output && self.expanded.contains(run_id);
        let mut caption = c.t(label);
        if let Some(ms) = result.and_then(|r| r.duration_ms) {
            caption.push_str(&format!(" · {}", format_duration(ms, c)));
        }
        if status == LogStatus::Success {
            caption.push_str(" · ");
            caption.push_str(&if lines == 0 {
                c.t("mcp.resultNoOutput")
            } else {
                let word = if c.config.language == "en" {
                    if lines == 1 {
                        "mcp.lineOne"
                    } else {
                        "mcp.lineMany"
                    }
                } else {
                    match (lines % 10, lines % 100) {
                        (_, 11..=14) => "mcp.lineMany",
                        (1, _) => "mcp.lineOne",
                        (2..=4, _) => "mcp.lineFew",
                        _ => "mcp.lineMany",
                    }
                };
                format!("{} {lines} {}", c.t("mcp.resultReceived"), c.t(word))
            });
        } else if status != LogStatus::Cancelled
            && let Some(code) = result.and_then(|r| r.exit_code)
        {
            caption.push_str(&format!(" · {} {code}", c.t("mcp.exitCode")));
        }
        let mut summary = row().min_w_0().gap(px(8.)).flex_wrap().child(
            row()
                .gap(px(5.))
                .min_w_0()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .child(status_icon(glyph, 14., color))
                .child(div().min_w_0().child(caption)),
        );
        if status != LogStatus::Success
            && let Some(error) = result
                .and_then(|r| r.error.as_deref())
                .or(action.error.as_deref())
        {
            let error = c.t(error);
            let shortened = if status != LogStatus::Cancelled && error.chars().count() > 120 {
                format!("· {}…", error.chars().take(120).collect::<String>())
            } else if status == LogStatus::Cancelled {
                error.clone()
            } else {
                format!("· {error}")
            };
            summary = summary.child(
                div()
                    .id(SharedString::from(format!("mcp-error-{run_id}")))
                    .min_w_0()
                    .text_color(rgb(if status == LogStatus::Cancelled {
                        color
                    } else {
                        p.muted
                    }))
                    .child(shortened)
                    .when(status != LogStatus::Cancelled, |d| {
                        d.tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(error.clone()).build(window, cx)
                        })
                    }),
            );
        }
        if has_output {
            let id = run_id.clone();
            summary = summary.child(
                action_control(
                    c,
                    SharedString::from(format!("mcp-result-{run_id}")),
                    if expanded {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    },
                    13.,
                    true,
                )
                .px(px(8.))
                .py(px(2.))
                .gap(px(4.))
                .child(c.t(if expanded {
                    "mcp.hideResult"
                } else {
                    "mcp.showResult"
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(mcp) = this.mcp_tabs.get_mut(&tab)
                        && !mcp.expanded.remove(&id)
                    {
                        mcp.expanded.insert(id.clone());
                    }
                    cx.notify();
                })),
            );
        }
        card.child(
            footer.child(
                column()
                    .mt(px(6.))
                    .gap(px(4.))
                    .child(summary)
                    .when(expanded, |d| {
                        let mut output = stdout.to_owned();
                        if !stderr.trim().is_empty() {
                            if !stdout.trim().is_empty() {
                                output.push_str("\n\n");
                            }
                            output.push_str("[stderr]\n");
                            output.push_str(stderr);
                        }
                        d.child(column().mt(px(8.)).min_w_0().child(CodeBlock {
                            id: SharedString::from(format!("mcp-output-{tab}-{run_id}")),
                            text: output,
                            prompt_color: None,
                            background: rgba(0x00000026),
                            border: Some(rgba(p.border)),
                            max_height: 320.,
                            padding_y: 10.,
                        }))
                    }),
            ),
        )
    }
}

impl Action {
    fn presentation(&self, c: &Client, is_s3: bool) -> (String, String, bool) {
        let tool = self.tool_name.as_deref().unwrap_or_default();
        let is_exec = matches!(tool, "execute_command" | "run_command");
        let heading = match tool {
            "execute_command" | "run_command" => {
                command_heading(self.command.as_deref().unwrap_or_default())
            }
            "read_file" | "terminal_read" => "mcp.actReadFile",
            "write_file" => "mcp.actWriteFile",
            "list_directory" => "mcp.actSearchFiles",
            "list_connections" => "mcp.actSystemInfo",
            "s3_create_bucket" => "s3.actBucketCreate",
            "s3_delete_bucket" => "s3.actBucketDelete",
            "s3_create_folder" => "s3.actFolderCreate",
            "s3_delete_folder" => "s3.actFolderDelete",
            "s3_delete_object" => "mcp.actDeleteFile",
            "s3_copy" => "s3.actCopy",
            "s3_move" => "s3.actMove",
            "s3_rename" => "s3.actRename",
            "s3_presign" => "s3.actPresign",
            "s3_get_acl" | "s3_get_bucket_policy" => "s3.actGetAccess",
            "s3_set_acl" | "s3_set_bucket_policy" | "s3_delete_bucket_policy" => "s3.actSetAccess",
            "s3_get_metadata" => "s3.actGetMetadata",
            "s3_set_metadata" => "s3.actSetMetadata",
            "upload" if is_s3 => "s3.actUpload",
            "download" if is_s3 => "s3.actDownload",
            _ => "mcp.actFallback",
        };
        let args = self.args.as_ref().and_then(Value::as_object);
        let preview = if is_exec {
            self.command
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| args?.get("command")?.as_str().map(str::to_owned))
        } else {
            args.and_then(|args| args.get("path"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        }
        .unwrap_or_else(|| {
            args.into_iter()
                .flatten()
                .filter(|(key, value)| {
                    !matches!(
                        key.as_str(),
                        "connection_id"
                            | "connectionId"
                            | "session_id"
                            | "sessionId"
                            | "tool_name"
                            | "toolName"
                            | "target"
                            | "tool_call_id"
                            | "toolCallId"
                            | "request_id"
                            | "requestId"
                            | "session"
                            | "connection"
                            | "agent"
                            | "client"
                            | "cwd"
                            | "content"
                    ) && (value.is_string() || value.is_boolean() || value.is_number())
                })
                .map(|(key, value)| {
                    format!(
                        "{key}: {}",
                        value
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value.to_string())
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        });
        (c.t(heading), preview, is_exec)
    }
}

fn command_heading(command: &str) -> &'static str {
    let command = command.trim().trim_start_matches('$').trim().to_lowercase();
    let mut command = command.as_str();
    for prefix in ["sudo ", "nohup ", "command "] {
        if let Some(rest) = command.strip_prefix(prefix) {
            command = rest.trim_start();
        }
    }
    if let Some(rest) = command.strip_prefix("timeout ")
        && let Some((_, rest)) = rest.split_once(char::is_whitespace)
    {
        command = rest.trim_start();
    }
    match command
        .split(|ch: char| ch.is_whitespace() || ch == ';' || ch == '&')
        .next()
        .unwrap_or_default()
    {
        "systemctl"
            if ["is-active", "is-enabled", "is-failed", "status"]
                .iter()
                .any(|token| command.contains(token)) =>
        {
            "mcp.actCheckServices"
        }
        "systemctl" | "service" | "rc-service" => "mcp.actManageService",
        "journalctl" if command.contains("ssh") => "mcp.actCheckSshEvents",
        "journalctl" => "mcp.actReadLogs",
        "rm" if command.contains("/tmp/") => "mcp.actRemoveTempFile",
        "rm" => "mcp.actRemoveFile",
        "mv" => "mcp.actMoveFile",
        "cp" => "mcp.actCopyFile",
        "ls" | "find" | "glob" => "mcp.actListFiles",
        "cat" | "less" | "more" | "head" | "tail" | "wc" | "stat" | "file" => "mcp.actReadFile",
        "mkdir" | "touch" => "mcp.actCreateFile",
        "ps" | "top" | "pgrep" => "mcp.actCheckProcesses",
        "df" | "du" | "free" | "uptime" | "uname" | "whoami" | "id" => "mcp.actCheckSystem",
        "ping" | "ss" | "netstat" | "ip" | "curl" | "wget" | "dig" | "nslookup" | "whois"
        | "hostname" => "mcp.actCheckNetwork",
        "apt" | "apt-get" | "dpkg" | "yum" | "dnf" | "npm" | "pip" | "pip3" | "gem" => {
            "mcp.actInstallPackages"
        }
        "grep" | "rg" | "findstr" => "mcp.actSearchText",
        "git" => "mcp.actGit",
        "docker" | "docker-compose" | "podman" => "mcp.actDocker",
        _ => "mcp.actExecute",
    }
}

fn format_duration(ms: u64, c: &Client) -> String {
    if ms < 1000 {
        return format!("{ms} {}", c.t("mcp.millisecond"));
    }
    let seconds = ms as f64 / 1000.;
    if seconds < 60. {
        let seconds = if seconds < 10. {
            format!("{:.1}", (seconds * 10.).round() / 10.)
        } else {
            format!("{}", seconds.round())
        };
        return format!("{seconds} {}", c.t("mcp.second"));
    }
    format!(
        "{} {} {} {}",
        ms / 60_000,
        c.t("mcp.minute"),
        (seconds % 60.).round(),
        c.t("mcp.second")
    )
}

fn status_icon(glyph: &'static str, size: f32, color: u32) -> AnyElement {
    if glyph == "loader-circle" {
        Spinner::new()
            .icon(icon(glyph, size))
            .with_size(px(size))
            .color(rgb(color).into())
            .into_any_element()
    } else {
        icon(glyph, size).text_color(rgb(color)).into_any_element()
    }
}

fn action_control(
    c: &Client,
    id: SharedString,
    glyph: &str,
    size: f32,
    muted: bool,
) -> Stateful<Div> {
    let p = c.ui.palette();
    center()
        .id(id)
        .rounded(px(6.))
        .border_1()
        .border_color(rgba(p.border))
        .bg(rgb(p.surface))
        .text_color(rgb(if muted { p.muted } else { p.text }))
        .font_weight(FontWeight::NORMAL)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |d| {
            d.bg(rgb(p.hover))
                .border_color(rgb(p.muted))
                .text_color(rgb(p.text))
        })
        .child(icon(glyph, size))
}

#[derive(IntoElement)]
struct CodeBlock {
    id: SharedString,
    text: String,
    prompt_color: Option<Hsla>,
    background: Rgba,
    border: Option<Rgba>,
    max_height: f32,
    padding_y: f32,
}

impl RenderOnce for CodeBlock {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = window
            .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::default())
            .read(cx)
            .clone();
        let text = gpui_base::SelectableText::new("code-text", self.text);
        let text = if let Some(color) = self.prompt_color {
            text.highlights([(
                0.."$\u{a0}".len(),
                HighlightStyle {
                    color: Some(color),
                    ..Default::default()
                },
            )])
        } else {
            text
        };
        // The scroll viewport must follow its text height until it reaches the limit.
        // A full-height scroll wrapper inside an auto-sized card overlaps its footer.
        column()
            .id(self.id)
            .relative()
            .flex_none()
            .w_full()
            .h_auto()
            .max_h(px(self.max_height))
            .rounded(px(6.))
            .bg(self.background)
            .when_some(self.border, |d, border| d.border_1().border_color(border))
            .overflow_hidden()
            .child(
                column()
                    .id("code-scroll")
                    .min_h_0()
                    .w_full()
                    .h_auto()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .min_w_0()
                            .px(px(12.))
                            .py(px(self.padding_y))
                            .font_family("JetBrains Mono")
                            .whitespace_normal()
                            .cursor(CursorStyle::IBeam)
                            .child(text),
                    ),
            )
            .vertical_scrollbar(&scroll)
    }
}
