use super::*;
use std::collections::VecDeque;
use tokio::sync::oneshot;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NotificationKind {
    Error,
    Info,
    Success,
}

struct Notification {
    title: String,
    message: String,
    kind: NotificationKind,
    action: Option<(String, oneshot::Sender<bool>)>,
}

pub(super) struct Notifications {
    pending: VecDeque<Notification>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    toast: Option<String>,
    toast_timer: Option<Task<()>>,
}

impl Notifications {
    pub fn new(cx: &mut Context<Client>) -> Self {
        Self {
            pending: VecDeque::new(),
            focus: cx.focus_handle(),
            previous_focus: None,
            toast: None,
            toast_timer: None,
        }
    }

    pub fn modal_open(&self) -> bool {
        !self.pending.is_empty()
    }
}

impl Client {
    pub(super) fn notify_error(&mut self, title: &str, message: &str, cx: &mut Context<Self>) {
        let title = self.t(title);
        let message = self.t(message);
        if self.notifications.pending.iter().any(|entry| {
            entry.kind == NotificationKind::Error
                && entry.title == title
                && entry.message == message
        }) {
            return;
        }
        self.notifications.pending.push_back(Notification {
            title,
            message,
            kind: NotificationKind::Error,
            action: None,
        });
        cx.notify();
    }

    pub(super) fn confirm_notification(
        &mut self,
        title: &str,
        message: String,
        action: &str,
        kind: NotificationKind,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<bool> {
        let (sender, receiver) = oneshot::channel();
        self.notifications.pending.push_back(Notification {
            title: self.t(title),
            message,
            kind,
            action: Some((self.t(action), sender)),
        });
        cx.notify();
        receiver
    }

    pub(super) fn notify_success(&mut self, message: &str, cx: &mut Context<Self>) {
        self.notifications.toast = Some(self.t(message));
        self.notifications.toast_timer = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(5))
                .await;
            let _ = view.update(cx, |this, cx| {
                this.notifications.toast = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn close_notification(&mut self, confirmed: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(notification) = self.notifications.pending.pop_front() {
            if let Some((_, sender)) = notification.action {
                let _ = sender.send(confirmed);
            }
        }
        if !self.notifications.modal_open() {
            if let Some(focus) = self.notifications.previous_focus.take() {
                focus.focus(w, cx);
            } else {
                w.blur(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn notification_overlay(
        &mut self,
        w: &mut Window,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let notification = self.notifications.pending.front()?;
        let focus = &self.notifications.focus;
        if !focus.is_focused(w) {
            self.notifications.previous_focus = w.focused(cx);
            // Focus is transferred after rendering so input in an underlying tab cannot receive keys.
            let view = cx.weak_entity();
            let focus = focus.clone();
            w.on_next_frame(move |w, cx| {
                if view
                    .read_with(cx, |this, _| this.notifications.modal_open())
                    .unwrap_or(false)
                {
                    focus.focus(w, cx);
                }
            });
        }
        let p = self.ui.palette();
        let (glyph, color) = match notification.kind {
            NotificationKind::Error => ("circle-alert", 0xe81123),
            NotificationKind::Info => ("info", p.accent),
            NotificationKind::Success => ("circle-check", 0x4caf50),
        };
        let buttons = if let Some((label, _)) = &notification.action {
            row()
                .gap(px(10.))
                .child(
                    self.button("notification-cancel", self.t("common.cancel"), false)
                        .flex_1()
                        .h(px(46.))
                        .on_click(
                            cx.listener(|this, _, w, cx| this.close_notification(false, w, cx)),
                        ),
                )
                .child(
                    Self::button_with_colors(
                        "notification-confirm",
                        label.clone(),
                        rgb(0xef4444),
                        rgb(0xffffff),
                        rgb(0xdc2626).into(),
                    )
                    .flex_1()
                    .h(px(46.))
                    .on_click(cx.listener(|this, _, w, cx| this.close_notification(true, w, cx))),
                )
        } else {
            row().child(
                self.button("notification-ok", "OK", true)
                    .w_full()
                    .h(px(46.))
                    .on_click(cx.listener(|this, _, w, cx| this.close_notification(true, w, cx))),
            )
        };
        Some(
            center()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x00000080))
                .track_focus(focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                    cx.stop_propagation();
                    if event.keystroke.key == "escape" {
                        this.close_notification(false, w, cx);
                    } else if event.keystroke.key == "enter"
                        && this
                            .notifications
                            .pending
                            .front()
                            .is_some_and(|entry| entry.action.is_none())
                    {
                        this.close_notification(true, w, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, w, cx| this.close_notification(false, w, cx)),
                )
                .child(
                    self.surface()
                        .flex()
                        .flex_col()
                        .max_h(relative(0.94))
                        .w(px(400.))
                        .max_w(relative(0.9))
                        .rounded(px(20.))
                        .p(px(30.))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            column()
                                .items_center()
                                .flex_none()
                                .gap(px(15.))
                                .mb(px(20.))
                                .child(icon(glyph, 32.).text_color(rgb(color)))
                                .child(
                                    div()
                                        .text_size(px(self.font() * 1.4))
                                        .font_weight(FontWeight::BOLD)
                                        .text_center()
                                        .child(notification.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id("notification-message")
                                .min_h_0()
                                .max_h(px(300.))
                                .overflow_y_scrollbar()
                                .px(px(10.))
                                .mb(px(25.))
                                .opacity(0.8)
                                .child(notification.message.clone()),
                        )
                        .child(buttons.flex_none()),
                ),
        )
    }

    pub(super) fn toast_overlay(&self, cx: &Context<Self>) -> Option<Div> {
        let message = self.notifications.toast.as_ref()?;
        Some(
            center()
                .absolute()
                .bottom(px(30.))
                .left_0()
                .right_0()
                .child(
                    self.surface()
                        .rounded_full()
                        .shadow_lg()
                        .px(px(20.))
                        .py(px(10.))
                        .max_w(relative(0.9))
                        .child(
                            row()
                                .gap(px(10.))
                                .child(icon("circle-check", 20.).text_color(rgb(0x2ea44f)))
                                .child(div().min_w_0().child(message.clone()))
                                .child(self.icon_button("toast-close", "x", 16.).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.notifications.toast = None;
                                        this.notifications.toast_timer = None;
                                        cx.notify();
                                    }),
                                )),
                        ),
                ),
        )
    }
}
