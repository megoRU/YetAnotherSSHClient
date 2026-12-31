use super::*;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const KEY_CONTEXT: &str = "YasshNotification";

pub(super) fn init(cx: &mut App) {
    // Let the modal handle both directions of focus traversal before the root.
    cx.bind_keys([
        KeyBinding::new("tab", NoAction, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", NoAction, Some(KEY_CONTEXT)),
    ]);
}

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

struct Toast {
    message: String,
    shown: Instant,
    closing: Option<Instant>,
}

impl Toast {
    fn visibility(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return if self.closing.is_some() { 0. } else { 1. };
        }
        let now = Instant::now();
        let entered = self.closing.unwrap_or(now).duration_since(self.shown);
        let exit = self
            .closing
            .map_or(0., |start| now.duration_since(start).as_secs_f32());
        let t = ((entered.as_secs_f32() / 0.22).min(1.) - exit / 0.18).max(0.);
        t * t * (3. - 2. * t)
    }
}

pub(super) struct Notifications {
    pending: VecDeque<Notification>,
    focus: FocusHandle,
    confirm_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    toast: Option<Toast>,
    toast_timer: Option<Task<()>>,
}

impl Notifications {
    pub fn new(cx: &mut Context<Client>) -> Self {
        Self {
            pending: VecDeque::new(),
            focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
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
        self.notifications.toast = Some(Toast {
            message: self.t(message),
            shown: Instant::now(),
            closing: None,
        });
        self.notifications.toast_timer = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = view.update(cx, Self::dismiss_toast);
        }));
        cx.notify();
    }

    fn close_notification(&mut self, confirmed: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(notification) = self.notifications.pending.pop_front() {
            if let Some((_, sender)) = notification.action {
                let _ = sender.send(confirmed);
            }
        }
        if self.notifications.modal_open() {
            self.notifications.focus.focus(w, cx);
        } else if let Some(focus) = self.notifications.previous_focus.take() {
            focus.focus(w, cx);
        } else {
            w.blur(cx);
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
        let confirm = &self.notifications.confirm_focus;
        let has_action = notification.action.is_some();
        if !focus.is_focused(w) && !confirm.is_focused(w) {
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
                        .role(Role::Button)
                        .track_focus(focus)
                        .focus(|d| d.border_2().border_color(rgb(p.text)))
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
                    .role(Role::Button)
                    .track_focus(confirm)
                    .focus(|d| d.border_2().border_color(rgb(p.text)))
                    .flex_1()
                    .h(px(46.))
                    .on_click(cx.listener(|this, _, w, cx| this.close_notification(true, w, cx))),
                )
        } else {
            row().child(
                self.button("notification-ok", "OK", true)
                    .role(Role::Button)
                    .track_focus(focus)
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
                .key_context(KEY_CONTEXT)
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                    cx.stop_propagation();
                    let confirm = this.notifications.confirm_focus.is_focused(w);
                    match event.keystroke.key.as_str() {
                        "escape" => this.close_notification(false, w, cx),
                        "tab" if has_action && !confirm => {
                            this.notifications.confirm_focus.focus(w, cx)
                        }
                        "tab" if has_action => this.notifications.focus.focus(w, cx),
                        "enter" | "space"
                            if !event.is_held
                                && event.keystroke.modifiers == Modifiers::default() =>
                        {
                            this.close_notification(!has_action || confirm, w, cx);
                        }
                        _ => {}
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

    fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if let Some(toast) = &mut self.notifications.toast {
            toast.closing.get_or_insert_with(Instant::now);
            cx.notify();
        }
    }

    pub(super) fn toast_overlay(&mut self, window: &mut Window, cx: &Context<Self>) -> Option<Div> {
        let toast = self.notifications.toast.as_ref()?;
        let visibility = toast.visibility(cx.reduce_motion());
        if toast.closing.is_some() && visibility == 0. {
            self.notifications.toast = None;
            self.notifications.toast_timer = None;
            return None;
        }
        if visibility < 1. || toast.closing.is_some() {
            window.request_animation_frame();
        }
        let p = self.ui.palette();
        Some(
            center()
                .absolute()
                .bottom(px(30. - 100. * (1. - visibility)))
                .opacity(visibility)
                .left_0()
                .right_0()
                .child(
                    self.surface()
                        .occlude()
                        .rounded_full()
                        .shadow_lg()
                        .px(px(20.))
                        .py(px(10.))
                        .max_w(relative(0.9))
                        .child(
                            row()
                                .gap(px(10.))
                                .child(icon("circle-check", 20.).text_color(rgb(0x2ea44f)))
                                .child(div().min_w_0().child(toast.message.clone()))
                                .child(
                                    self.icon_button("toast-close", "x", 16., self.t("common.close"))
                                        .flex_none()
                                        .rounded_full()
                                        .text_color(rgb(p.muted))
                                        .hover(move |d| d.bg(rgb(p.hover)).text_color(rgb(p.text)))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.dismiss_toast(cx)),
                                        ),
                                ),
                        ),
                ),
        )
    }
}
