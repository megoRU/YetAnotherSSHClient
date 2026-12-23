use super::*;
use mcp::{LogItem, LogStatus};
use std::collections::HashMap;

pub(super) struct Action {
    run_id: String,
    tool_name: Option<String>,
    command: Option<String>,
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
            .min_h_0()
            .p(px(20.))
            .gap(px(16.))
            .child(
                row()
                    .flex_none()
                    .justify_between()
                    .child(
                        row()
                            .gap(px(8.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(c.font() * 1.1))
                            .child(icon("terminal", 18.).text_color(rgb(p.accent)))
                            .child(c.t("mcp.agentActivityLog")),
                    )
                    .child(
                        div()
                            .text_color(rgb(p.muted))
                            .child(format!("{count} {}", c.t(word))),
                    ),
            )
            .child(if self.actions.is_empty() {
                column()
                    .flex_1()
                    .min_h_0()
                    .justify_center()
                    .items_center()
                    .gap(px(12.))
                    .p(px(20.))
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
                    .overflow_y_scrollbar()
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
        let Action {
            run_id,
            tool_name,
            command,
            status,
            timestamp,
            ..
        } = action;
        let (status, timestamp) = action
            .result
            .as_ref()
            .map_or((*status, *timestamp), |result| {
                (result.status, result.timestamp)
            });
        let p = c.ui.palette();
        let (glyph, color, label) = match status {
            LogStatus::Pending => ("clock", 0xd9822b, "mcp.timelineWaitingApproval"),
            LogStatus::Running | LogStatus::Approved => {
                ("loader-circle", p.accent, "mcp.timelineExecuting")
            }
            LogStatus::Success => ("circle-check", 0x2ea44f, "mcp.statusSuccess"),
            LogStatus::Cancelled => ("ban", 0xd9822b, "mcp.timelineRunCancelled"),
            LogStatus::Failed | LogStatus::Rejected => ("circle-x", 0xef4444, "mcp.statusFailed"),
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
        let heading = match tool_name.as_deref() {
            Some("execute_command") => c.t("mcp.actExecute"),
            Some(name) => name.to_owned(),
            None => c.t("mcp.actFallback"),
        };
        let run = run_id.clone();
        let mut card = c.surface().flex_none().p(px(12.)).child(
            row()
                .gap(px(8.))
                .child(icon(glyph, 15.).text_color(rgb(color)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(heading),
                )
                .child(div().text_color(rgb(p.muted)).child(when))
                .when(active, |d| {
                    d.child(
                        c.button(
                            SharedString::from(format!("mcp-cancel-{run}")),
                            c.t("common.cancel"),
                            false,
                        )
                        .h(px(26.))
                        .on_click(cx.listener(move |this, _, _, _| {
                            let state = this.services.backend.mcp.clone();
                            let id = run.clone();
                            this.runtime
                                .spawn(async move { mcp::cancel_run(&state, &id).await });
                        })),
                    )
                }),
        );
        if let Some(command) = command {
            card = card.child(
                div()
                    .max_h(px(180.))
                    .overflow_y_scrollbar()
                    .id(SharedString::from(format!("mcp-preview-{run_id}")))
                    .mt(px(8.))
                    .rounded(px(6.))
                    .bg(rgb(p.hover))
                    .px(px(12.))
                    .py(px(8.))
                    .child(command.clone()),
            );
        }
        let mut summary = row()
            .mt(px(6.))
            .gap(px(8.))
            .flex_wrap()
            .child(div().text_color(rgb(color)).child(c.t(label)));
        if let Some(Outcome {
            stdout,
            stderr,
            error,
            exit_code,
            duration_ms,
            ..
        }) = &action.result
        {
            if let Some(ms) = duration_ms {
                summary = summary.child(
                    div().text_color(rgb(p.muted)).child(
                        c.t("mcp.timelineDoneIn")
                            .replace("{ms}", &format!("{ms} {}", c.t("mcp.millisecond"))),
                    ),
                );
            }
            if let Some(code) = exit_code.filter(|code| *code != 0) {
                summary = summary.child(
                    div()
                        .text_color(rgb(p.muted))
                        .child(format!("{} {code}", c.t("mcp.exitCode"))),
                );
            }
            if let Some(error) = error {
                summary = summary.child(div().text_color(rgb(p.muted)).child(c.t(error)));
            }
            let stdout = stdout.as_deref().unwrap_or_default();
            let stderr = stderr.as_deref().unwrap_or_default();
            let expanded = self.expanded.contains(run_id);
            if !stdout.trim().is_empty() || !stderr.trim().is_empty() {
                let id = run_id.clone();
                summary = summary.child(
                    c.button(
                        SharedString::from(format!("mcp-result-{run_id}")),
                        icon(
                            if expanded {
                                "chevron-up"
                            } else {
                                "chevron-down"
                            },
                            13.,
                        ),
                        false,
                    )
                    .h(px(26.))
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
                if expanded {
                    return card.child(summary).child(
                        div()
                            .max_h(px(320.))
                            .overflow_y_scrollbar()
                            .id(SharedString::from(format!("mcp-output-{run_id}")))
                            .mt(px(8.))
                            .rounded(px(6.))
                            .bg(rgb(p.hover))
                            .p(px(10.))
                            .when(!stdout.is_empty(), |d| {
                                d.child(div().child(stdout.to_owned()))
                            })
                            .when(!stderr.is_empty(), |d| {
                                d.child(div().child(format!("[stderr]\n{stderr}")))
                            }),
                    );
                }
            }
        }
        card.child(summary)
    }
}
