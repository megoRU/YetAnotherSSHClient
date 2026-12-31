use super::*;
use gpui_base::{
    Align, ElementExt as _, POPUP_PRIORITY, Placement, Positioner, Select,
    actions::{SelectDown, SelectUp},
};
use std::rc::Rc;

const MENU_GAP: Pixels = px(5.);
const WINDOW_MARGIN: Pixels = px(8.);

type ApplySelection = Box<dyn Fn(&mut Client, String, &mut Window, &mut Context<Client>)>;

struct SelectState {
    focus: FocusHandle,
    bounds: Bounds<Pixels>,
    scroll: ScrollHandle,
    open: bool,
    cursor: usize,
}

impl SelectState {
    fn set_open(&mut self, open: bool, selected: Option<usize>) {
        self.open = open;
        if open {
            self.cursor = selected.unwrap_or_default();
            self.scroll = ScrollHandle::default();
            self.scroll.scroll_to_item(self.cursor);
        }
    }

    fn move_cursor(&mut self, delta: isize, options: usize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(delta)
            .min(options.saturating_sub(1));
        self.scroll.scroll_to_item(self.cursor);
    }
}

#[derive(IntoElement)]
pub(crate) struct SettingsSelect {
    id: SharedString,
    width: Pixels,
    value: String,
    options: Vec<(String, String)>,
    disabled: bool,
    owner: WeakEntity<Client>,
    apply: ApplySelection,
    surface: Rgba,
    text: Rgba,
    border: Rgba,
    hover: Rgba,
    accent: Rgba,
    font: Pixels,
}

impl SettingsSelect {
    pub(super) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for SettingsSelect {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let selected = self
            .options
            .iter()
            .position(|(value, _)| *value == self.value);
        let title: SharedString = selected
            .map(|index| self.options[index].1.clone())
            .unwrap_or(self.value)
            .into();
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| SelectState {
            focus: cx.focus_handle(),
            bounds: Bounds::default(),
            scroll: ScrollHandle::default(),
            open: false,
            cursor: 0,
        });
        let focus = state.read(cx).focus.clone();
        let focused = focus.is_focused(window);
        if state.read(cx).open && (!focused || self.disabled) {
            state.update(cx, |state, _| state.open = false);
        }
        let open = state.read(cx).open;
        let change_open = {
            let state = state.clone();
            let focus = focus.clone();
            move |open, window: &mut Window, cx: &mut App| {
                state.update(cx, |state, _| state.set_open(open, selected));
                focus.focus(window, cx);
                window.refresh();
            }
        };
        let option_count = self.options.len();
        let options = Rc::new(self.options);
        let commit = Rc::new({
            let state = state.clone();
            let options = options.clone();
            move |index: usize, window: &mut Window, cx: &mut App| {
                let Some((value, _)) = options.get(index) else {
                    return;
                };
                state.update(cx, |state, _| state.open = false);
                focus.focus(window, cx);
                let _ = self.owner.update(cx, |client, cx| {
                    (self.apply)(client, value.clone(), window, cx);
                    cx.notify();
                });
                window.refresh();
            }
        });
        let trigger = row()
            .id("trigger")
            .w_full()
            .h(self.font * 1.5 + px(18.))
            .justify_between()
            .gap(px(8.))
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(self.border)
            .bg(self.surface)
            .text_color(self.text)
            .text_size(self.font)
            .line_height(relative(1.5))
            .child(div().min_w_0().truncate().child(title.clone()))
            .child(
                div()
                    .flex_none()
                    .opacity(0.7)
                    .child(icon(if open { "chevron-up" } else { "chevron-down" }, 16.)),
            )
            .on_prepaint({
                let state = state.clone();
                move |bounds, window, cx| {
                    let visible = window.content_mask().bounds.intersects(&bounds);
                    state.update(cx, |state, _| {
                        if state.open && (!visible || state.bounds != bounds) {
                            state.open &= visible;
                            window.on_next_frame(|window, _| window.refresh());
                        }
                        state.bounds = bounds;
                    });
                }
            })
            .when(self.disabled, |d| d.opacity(0.5))
            .when(!self.disabled, |d| {
                let change_open = change_open.clone();
                d.cursor_pointer()
                    .when(focused, |d| d.border_color(self.accent))
                    .hover(move |d| d.bg(self.hover).border_color(self.accent))
                    .on_click(move |_, window, cx| change_open(!open, window, cx))
            });

        let mut select = Select::new(self.id)
            .w_full()
            .open(open)
            .disabled(self.disabled)
            .focus_handle(&state.read(cx).focus)
            .accessibility_value(title)
            .on_open_change(change_open)
            .on_confirm({
                let state = state.clone();
                let commit = commit.clone();
                move |window, cx| {
                    let cursor = state.read(cx).cursor;
                    commit(cursor, window, cx);
                }
            })
            .child(trigger);
        if open {
            let SelectState {
                bounds,
                scroll,
                cursor,
                ..
            } = state.read(cx);
            let (bounds, scroll, cursor) = (*bounds, scroll.clone(), *cursor);
            let above = bounds.top() - MENU_GAP - WINDOW_MARGIN;
            let below = window.viewport_size().height - bounds.bottom() - MENU_GAP - WINDOW_MARGIN;
            let max_height = px(300.).min(above.max(below)).max(px(10.));
            let list = column()
                .id("options")
                .role(Role::ListBox)
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .p(px(4.))
                .text_size(self.font)
                .line_height(relative(1.5))
                .children(options.iter().enumerate().map(|(index, (_, label))| {
                    let active = Some(index) == selected;
                    let commit = commit.clone();
                    div()
                        .id(("option", index))
                        .role(Role::ListBoxOption)
                        .aria_selected(active)
                        .when(index == cursor, |d| d.aria_active_descendant())
                        .flex_none()
                        .px(px(12.))
                        .py(px(8.))
                        .mb(px(2.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(active, |d| {
                            d.bg(self.accent)
                                .text_color(rgb(0xffffff))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!active, |d| {
                            d.when(index == cursor, |d| d.bg(self.hover))
                                .hover(move |d| d.bg(self.hover))
                        })
                        .child(label.clone())
                        .on_click(move |_, window, cx| commit(index, window, cx))
                }));
            let panel = column()
                .w(bounds.size.width)
                .max_h(max_height)
                .occlude()
                .border_1()
                .border_color(self.border)
                .rounded(px(10.))
                .bg(self.surface)
                .text_color(self.text)
                .shadow(vec![
                    BoxShadow::new(px(0.), px(10.), rgba(0x00000026).into()).blur_radius(px(25.)),
                ])
                .child(list)
                .vertical_scrollbar(&scroll)
                .on_mouse_down_out({
                    let state = state.clone();
                    move |event, window, cx| {
                        if !state.read(cx).bounds.contains(&event.position) {
                            state.update(cx, |state, _| state.open = false);
                            window.refresh();
                        }
                    }
                });
            select = select.child(
                deferred(
                    Positioner::side(bounds)
                        .placement(Placement::Bottom)
                        .align(Align::Start)
                        .offset(MENU_GAP)
                        .margin(WINDOW_MARGIN)
                        .child(panel),
                )
                .with_priority(POPUP_PRIORITY),
            );
        }
        let navigate = move |delta, window: &mut Window, cx: &mut App| {
            if open {
                state.update(cx, |state, _| state.move_cursor(delta, option_count));
                window.refresh();
            } else {
                cx.propagate();
            }
        };
        div()
            .flex_none()
            .w(self.width)
            .on_action({
                let navigate = navigate.clone();
                move |_: &SelectDown, window, cx| navigate(1, window, cx)
            })
            .on_action(move |_: &SelectUp, window, cx| navigate(-1, window, cx))
            .child(select)
    }
}

impl Client {
    pub(crate) fn select(
        &self,
        field: &str,
        width: f32,
        value: &str,
        options: Vec<(String, String)>,
        cx: &Context<Self>,
        apply: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) -> SettingsSelect {
        let p = self.ui.palette();
        SettingsSelect {
            id: field.to_owned().into(),
            width: px(width),
            value: value.to_owned(),
            options,
            disabled: false,
            owner: cx.weak_entity(),
            apply: Box::new(apply),
            surface: rgb(p.surface),
            text: rgb(p.text),
            border: rgba(p.border),
            hover: rgb(p.hover),
            accent: rgb(p.primary),
            font: px(self.font()),
        }
    }
}
