use super::*;
use terminal::{Source, Status, Terminal};

pub(crate) struct LocalTab {
    terminal: Entity<Terminal>,
    exit: Option<Result<i32, String>>,
}

impl Client {
    pub(crate) fn open_local_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.next_tab;
        self.next_tab += 1;
        let client = cx.entity().downgrade();
        let history = self.config.terminal_scrollback;
        let terminal = cx.new(|cx| Terminal::new(client, Source::Local, history, cx));
        cx.subscribe_in(
            &terminal,
            window,
            move |this, terminal, status, window, cx| {
                let Some(local) = this.local_tabs.get_mut(&tab) else {
                    return;
                };
                match status {
                    Status::Fitted => terminal.update(cx, |terminal, cx| {
                        terminal.start_local(&this.runtime, window, cx);
                    }),
                    Status::Ready => {
                        if this.page == Page::Remote(tab) {
                            local.focus(window, cx);
                        }
                    }
                    Status::LocalExited(code) => local.exit = Some(Ok(*code)),
                    Status::LocalError(error) => local.exit = Some(Err(error.clone())),
                    Status::Ended { .. } => {}
                }
                cx.notify();
            },
        )
        .detach();
        self.local_tabs.insert(
            tab,
            LocalTab {
                terminal,
                exit: None,
            },
        );
        self.page = Page::Remote(tab);
        self.focus_remote_tab(tab, window, cx);
        cx.notify();
    }

    fn restart_local_terminal(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(local) = self.local_tabs.get_mut(&tab) else {
            return;
        };
        if local.exit.take().is_none() {
            return;
        }
        local.terminal.update(cx, |terminal, cx| {
            terminal.reset(cx);
            terminal.start_local(&self.runtime, window, cx);
        });
        cx.notify();
    }
}

impl LocalTab {
    pub(super) fn is_alternate(&self, cx: &App) -> bool {
        self.exit.is_none() && self.terminal.read(cx).is_alternate()
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.terminal.read(cx).focus_handle().focus(window, cx);
    }

    pub(crate) fn view(
        &self,
        tab: usize,
        c: &Client,
        window: &Window,
        cx: &Context<Client>,
    ) -> Div {
        let p = c.ssh_ui_palette(window);
        let mut layout = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(c.ssh_palette(window).background))
            .child(self.terminal.clone());
        if self.terminal.read(cx).is_ready() {
            return layout;
        }
        let content = match &self.exit {
            None => center()
                .gap(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.accent))
                .child(sftp_connection::connection_spinner(
                    "local-terminal-starting",
                    20.,
                    p.accent,
                    1000,
                ))
                .child(c.t("localTerminal.starting")),
            Some(exit) => {
                let (glyph, color, background, message) = match exit {
                    Ok(code) => {
                        let message = if *code == 0 {
                            c.t("localTerminal.exited")
                        } else {
                            c.t("localTerminal.exitedWithCode")
                                .replace("{code}", &code.to_string())
                        };
                        ("plug", p.text, 0xffffff0d, message)
                    }
                    Err(error) => (
                        "triangle-alert",
                        0xef4444,
                        0xef44441a,
                        c.t("localTerminal.shellStartError")
                            .replace("{message}", error),
                    ),
                };
                column()
                    .items_center()
                    .gap(px(24.))
                    .child(
                        center()
                            .size(px(48.))
                            .rounded(px(12.))
                            .bg(rgba(background))
                            .text_color(rgb(color))
                            .child(icon(glyph, 24.)),
                    )
                    .child(
                        div()
                            .max_w(px(420.))
                            .text_center()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(p.text))
                            .child(message),
                    )
                    .child(
                        center()
                            .gap(px(12.))
                            .child(
                                c.button("local-terminal-close", c.t("common.close"), false)
                                    .h_auto()
                                    .px(px(28.))
                                    .py(px(12.))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_remote(tab, cx);
                                        if let Page::Remote(next) = this.page {
                                            this.focus_remote_tab(next, window, cx);
                                        }
                                    })),
                            )
                            .child(
                                c.button(
                                    "local-terminal-restart",
                                    c.t("localTerminal.restart"),
                                    true,
                                )
                                .h_auto()
                                .px(px(28.))
                                .py(px(12.))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.restart_local_terminal(tab, window, cx)
                                    },
                                )),
                            ),
                    )
            }
        };
        layout = layout.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .p(px(40.))
                .child(content),
        );
        layout
    }
}
