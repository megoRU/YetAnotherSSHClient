use super::*;
mod menu;
use config::ServerCategory;
use gpui_base::{ElementExt as _, MotionReveal, Spring, spring};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

#[derive(Default)]
pub struct HomeState {
    add_hovered: bool,
    header_add_menu: Option<Bounds<Pixels>>,
    header_add_close: Option<Task<()>>,
    pub collapsed: HashSet<usize>,
    pub notice: Option<&'static str>,
    dialog: Option<CategoryDialog>,
    menu: Option<(usize, Point<Pixels>)>,
    forward_tab_menu: Option<(usize, Point<Pixels>)>,
    deleting_server: Option<usize>,
    server_drag: Weak<ServerDragPreview>,
}
struct CategoryDialog {
    index: Option<usize>,
    deleting: bool,
    name: Entity<InputState>,
}
#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Standard,
    Medium,
    Compact,
}
impl Layout {
    fn selector_icon(self) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                // Выравниваем контуры по физическим пикселям при любом масштабе окна.
                let cell = window.pixel_snap(px(6.));
                let gap = window.pixel_snap(px(4. / 3.));
                let stroke = window.pixel_snap(px(1.5));
                let offset = cell + gap;
                let side = offset + cell;
                let origin = window.pixel_snap_point(bounds.center() - point(side / 2., side / 2.));
                let color = window.text_style().color;
                let outline = |x, y, side, radius| {
                    quad(
                        Bounds::new(origin + point(x, y), size(side, side)),
                        radius,
                        transparent_black(),
                        stroke,
                        color,
                        BorderStyle::Solid,
                    )
                };

                match self {
                    Self::Standard => {
                        for y in [px(0.), offset] {
                            for x in [px(0.), offset] {
                                window.paint_quad(outline(x, y, cell, px(4. / 3.)));
                            }
                        }
                    }
                    Self::Medium => {
                        let inset = window.pixel_snap(px(0.5));
                        for y in [px(0.), offset] {
                            window.paint_quad(outline(px(0.), y, cell, px(4. / 3.)));
                            for line_y in [y + inset, y + cell - inset - stroke] {
                                let line =
                                    Bounds::new(origin + point(offset, line_y), size(cell, stroke));
                                window.paint_quad(fill(line, color).corner_radii(stroke / 2.));
                            }
                        }
                    }
                    Self::Compact => {
                        window.paint_quad(outline(px(0.), px(0.), side, px(2.)));
                        let y = window.pixel_snap((side - stroke) / 2.);
                        window.paint_quad(fill(
                            Bounds::new(
                                origin + point(stroke, y),
                                size(side - stroke * 2., stroke),
                            ),
                            color,
                        ));
                    }
                }
            },
        )
        .size(px(16.))
        .flex_none()
    }

    fn metrics(self) -> (f32, f32, f32, f32) {
        match self {
            Self::Standard => (280., 24., 16., 208.),
            Self::Medium => (320., 16., 12., 116.),
            Self::Compact => (240., 12., 8., 54.),
        }
    }
    fn base(self) -> Div {
        let (_, _, radius, height) = self.metrics();
        let card = div()
            .flex()
            .min_w_0()
            .min_h(px(height))
            .rounded(px(radius))
            .border_1()
            .cursor_pointer();
        match self {
            Self::Standard => card.flex_col().items_start().p(px(26.)).gap(px(18.)),
            Self::Medium => card.items_center().p(px(24.)).gap(px(18.)),
            Self::Compact => card.items_center().px(px(14.)).py(px(10.)).gap(px(16.)),
        }
    }
}
struct DragServer(usize);
struct ServerDragPreview {
    source: usize,
    target: Cell<Option<ServerDrop>>,
}

struct DragCard {
    client: WeakEntity<Client>,
    preview: Rc<ServerDragPreview>,
    layout: Layout,
    size: Size<Pixels>,
}

impl Render for DragCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(client) = self.client.upgrade() else {
            return div();
        };
        let client = client.read(cx);
        let Some(server) = client.config.favorites.get(self.preview.source) else {
            return div();
        };
        let p = client.ui.palette();
        client
            .server_card_body(server, self.layout, None)
            .w(self.size.width)
            .h(self.size.height)
            .border_color(rgb(p.accent))
            .bg(rgb(p.surface))
            .text_color(rgb(p.text))
            .text_size(px(client.font()))
            .font_family(client.config.ui_font_name.clone())
            .line_height(relative(1.5))
            .opacity(0.9)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ServerDrop {
    group: usize,
    slot: usize,
    header: bool,
}

struct DropGroup {
    index: usize,
    categorized: bool,
    servers: Vec<usize>,
    bounds: Cell<Option<Bounds<Pixels>>>,
    first_cell: Cell<Option<Bounds<Pixels>>>,
}

struct ServerDropZones {
    viewport: Cell<Option<Bounds<Pixels>>>,
    groups: Vec<Rc<DropGroup>>,
    columns: usize,
    gap: Pixels,
    has_headers: bool,
}

impl ServerDropZones {
    fn locate(&self, position: Point<Pixels>) -> Option<(&DropGroup, ServerDrop)> {
        if !self.viewport.get()?.contains(&position) {
            return None;
        }
        let group = self.groups.iter().find(|group| {
            group
                .bounds
                .get()
                .is_some_and(|bounds| bounds.contains(&position))
        })?;
        let count = group.servers.len();
        let mut target = ServerDrop {
            group: group.index,
            slot: count,
            header: true,
        };
        if let Some(cell) = group.first_cell.get() {
            // Как в Svelte, граница соседних ячеек проходит по центру зазора.
            let offset = position - cell.origin;
            let row = f32::from(offset.y + self.gap / 2.) / f32::from(cell.size.height + self.gap);
            if row >= 0. || !self.has_headers {
                let column =
                    f32::from(offset.x + self.gap / 2.) / f32::from(cell.size.width + self.gap);
                let slot = row as usize * self.columns + (column as usize).min(self.columns - 1);
                target.slot = slot.min(count);
                target.header = group.categorized
                    && count > 0
                    && count % self.columns == 0
                    && slot >= count;
            }
        }
        Some((group, target))
    }
}

fn drop_outline(element: Div, accent: u32) -> Div {
    element
        .border_2()
        .border_dashed()
        .border_color(rgb(accent))
        .bg(rgba((accent << 8) | 26))
}
impl Client {
    pub fn show_server_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.home_state.menu = Some((index, position));
        self.home_state.forward_tab_menu = None;
        cx.notify();
    }
    pub fn show_forward_tab_menu(
        &mut self,
        tab: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.home_state.menu = None;
        self.home_state.forward_tab_menu = Some((tab, position));
        cx.notify();
    }
    fn home_header(&self, width: f32, count: usize, window: &Window, cx: &Context<Self>) -> Div {
        let p = self.ui.palette();
        let (accent, hover) = (p.accent, p.hover);
        let narrow = width <= 900.;
        let add_anchor = Rc::new(Cell::new(None));
        let mut layouts = self
            .surface()
            .flex()
            .items_center()
            .flex_none()
            .h(px(36.))
            .p(px(2.))
            .gap(px(2.))
            .text_color(rgb(p.muted));
        for (size, layout) in [
            ("standard", Layout::Standard),
            ("medium", Layout::Medium),
            ("compact", Layout::Compact),
        ] {
            layouts = layouts.child(
                center()
                    .id(size)
                    .rounded(px(6.))
                    .w(px(32.))
                    .h(px(30.))
                    .cursor_pointer()
                    .child(layout.selector_icon())
                    .when(self.config.server_card_size == size, |d| {
                        d.bg(rgb(hover)).text_color(rgb(accent))
                    })
                    .hover(move |d| d.bg(rgb(hover)).text_color(rgb(accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.config.server_card_size = size.into();
                        this.save_preferences(cx);
                        cx.notify();
                    })),
            );
        }
        row()
            .flex_wrap()
            .gap(px(if narrow { 8. } else { 12. }))
            .mb(px(14.))
            .child(
                div()
                    .mr_auto()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(self.font() * 1.28))
                    .child(self.t(if count == 1 {
                        "home.server"
                    } else {
                        "home.servers"
                    })),
            )
            .child(layouts)
            .when(width > 680., |d| {
                d.child(
                    self.search_box(window, cx)
                        .flex_1()
                        .min_w(px(90.))
                        .flex_basis(px(120.))
                        .max_w(px(300.)),
                )
            })
            .child(
                self.button("new-category", icon("folder-plus", 18.), false)
                    .when(narrow, |d| d.px(px(10.)))
                    .when(!narrow, |d| d.child(self.t("home.category")))
                    .on_click(cx.listener(|this, _, w, cx| this.edit_category(None, false, w, cx))),
            )
            .child(
                self.button("new", icon("plus", 18.), true)
                    .child(self.t("home.addServer"))
                    .on_prepaint({
                        let anchor = add_anchor.clone();
                        move |bounds, _, _| anchor.set(Some(bounds))
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.home_state.header_add_close = None;
                            this.home_state.header_add_menu = add_anchor.get();
                            cx.notify();
                        } else {
                            this.schedule_header_add_close(cx);
                        }
                    }))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.home_state.header_add_menu = None;
                        this.open_remote(None, false, w, cx);
                    })),
            )
            .when(width <= 680., |d| {
                d.child(self.search_box(window, cx).w_full())
            })
    }

    pub fn search_box(&self, window: &Window, cx: &App) -> Div {
        let p = self.ui.palette();
        let sidebar = matches!(self.page, Page::Remote(_));
        let field = if sidebar {
            &self.sidebar_search
        } else {
            &self.search
        };
        self.surface()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .h(px(36.))
            .when(sidebar, |d| d.h(px(32.)).px(px(10.)).rounded(px(6.)))
            .when(field.focus_handle(cx).is_focused(window), |d| {
                d.border_color(rgb(p.accent))
            })
            .child(
                icon("search", if sidebar { 14. } else { 16. })
                    .text_color(rgb(p.muted))
                    .when(sidebar, |i| i.opacity(0.5)),
            )
            .child(
                div().min_w_0().flex_1().child(
                    Input::new(field)
                        .appearance(false)
                        .p_0()
                        .text_size(px(self.font() * if sidebar { 0.9 } else { 1. })),
                ),
            )
    }

    fn add_card(&self, layout: Layout, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.ui.palette();
        let (accent, hover, surface) = (p.accent, p.hover, p.surface);
        let (circle, plus, scale) = match layout {
            Layout::Standard => (52., 26., 1.18),
            Layout::Medium => (40., 22., 1.05),
            Layout::Compact => (28., 20., 1.05),
        };
        layout
            .base()
            .id("add-card")
            .relative()
            .group("add")
            .border_dashed()
            .border_color(rgba(p.border))
            .text_color(rgb(p.muted))
            .hover(move |d| d.bg(rgb(hover)).border_color(rgb(accent)))
            .when(layout != Layout::Compact || !self.home_state.add_hovered, |card| card.child(
                center()
                    .size(px(circle))
                    .rounded_full()
                    .bg(rgb(hover))
                    .group_hover("add", move |d| d.bg(rgb(surface)).text_color(rgb(accent)))
                    .child(icon("plus", plus)),
            ))
            .child(
                div()
                    .when(layout == Layout::Compact && self.home_state.add_hovered, |d| d.max_w(relative(0.52)).truncate())
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(self.font() * scale))
                    .child(self.t("home.addServer")),
            )
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.home_state.add_hovered = *hovered;
                cx.notify();
            }))
            .when(self.home_state.add_hovered, |card| {
                card.child(
                    row()
                        .id("add-s3")
                        .absolute()
                        .bottom(px(7.))
                        .right(px(8.))
                        .when(layout == Layout::Standard, |d| d.left(px(8.)).justify_center())
                        .gap(px(7.))
                        .px(px(11.))
                        .py(px(5.))
                        .rounded(px(7.))
                        .bg(rgb(accent))
                        .text_color(rgb(0xffffff))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(self.font() - 1.))
                        .cursor_pointer()
                        .hover(move |d| d.bg(Hsla::from(rgb(accent)).blend(rgba(0xffffff25).into())))
                        .child(icon("box", 16.))
                        .child(self.t("s3.add"))
                        .on_click(cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            this.home_state.add_hovered = false;
                            this.open_s3(None, true, w, cx);
                        })),
                )
            })
            .on_click(cx.listener(|this, _, w, cx| {
                this.home_state.add_hovered = false;
                this.open_remote(None, false, w, cx);
            }))
    }
    fn server_card_body(
        &self,
        server: &config::SshConfig,
        layout: Layout,
        menu: Option<Stateful<Div>>,
    ) -> Div {
        let p = self.ui.palette();
        let muted = p.muted;
        let name = if server.name.is_empty() {
            server.host.clone()
        } else {
            server.name.clone()
        };
        let compact = layout == Layout::Compact;
        let standard = layout == Layout::Standard;
        let size = if compact { 28. } else { 60. };
        let glyph = match layout {
            Layout::Standard => 46.,
            Layout::Medium => 36.,
            Layout::Compact => 18.,
        };
        let logo = center().size(px(size)).text_color(rgb(muted)).child(
            if server.s3.is_some() {
                icon("box", glyph).text_color(rgb(p.accent)).into_any_element()
            } else if let Some(os) = server.os_pretty_name.as_deref().filter(|s| !s.is_empty()) {
                os_icon(os, size * 1.15).into_any_element()
            } else {
                icon("server", glyph).into_any_element()
            },
        );
        let mut info = column()
            .flex_1()
            .min_w_0()
            .when(standard, |d| d.w_full())
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.2))
                    .child(name),
            );
        let mut host = row()
            .gap(px(7.))
            .min_w_0()
            .text_color(rgb(muted))
            .font_family("JetBrains Mono");
        if compact {
            host = host.pt(px(4.)).line_height(relative(1.)).opacity(0.7);
            if server.s3.is_some() {
                host = host.child(div().flex_none().child("S3"));
            }
        } else {
            let tag = |label: String| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(self.font() - 3.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(muted))
                    .rounded(px(4.))
                    .px(px(6.))
                    .py(px(2.))
                    .bg(rgb(p.hover))
                    .child(label)
            };
            info = info.child(
                row()
                    .gap(px(6.))
                    .mt(px(if standard { 8. } else { 4. }))
                    .mb(px(if standard { 0. } else { 4. }))
                    .child(tag(if server.s3.is_some() { "S3" } else { "SSH" }.into()))
                    .when(server.s3.is_none() && !server.user.trim().is_empty(), |d| {
                        d.child(tag(server.user.to_uppercase()))
                    })
                    .when_some(server.s3.as_ref().filter(|s3| !s3.bucket.is_empty()), |d, s3| {
                        d.child(tag(s3.bucket.clone()))
                    }),
            );
            host = host.child(icon("globe", 16.));
        }
        host = host.child(div().truncate().child(server.host.clone()));
        let card = layout.base().child(logo);
        if standard {
            card.child(info).child(
                row()
                    .w_full()
                    .gap(px(6.))
                    .justify_between()
                    .child(host)
                    .children(menu),
            )
        } else {
            card.child(info.child(host)).children(menu)
        }
    }

    fn server_card(
        &self,
        index: usize,
        layout: Layout,
        group: Rc<DropGroup>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.ui.palette();
        let (accent, muted, text, hover) = (p.accent, p.muted, p.text, p.hover);
        let standard = layout == Layout::Standard;
        let client = cx.entity().downgrade();
        let menu = self
            .icon_button(("options", index), "ellipsis", 20.)
            .size(px(if standard { 28. } else { 36. }))
            .when(standard, |d| d.mr(px(-4.)))
            .text_color(rgb(muted))
            .opacity(0.)
            .group_hover("server", |d| d.opacity(1.))
            .hover(move |d| d.bg(rgb(hover)).text_color(rgb(text)))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.show_server_menu(index, e.position(), cx);
            }));
        self.server_card_body(&self.config.favorites[index], layout, Some(menu))
            .id(("server", index))
            .group("server")
            .border_color(rgba(p.border))
            .bg(rgb(p.surface))
            .hover(move |d| d.border_color(rgb(accent)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.show_server_menu(index, e.position, cx);
                }),
            )
            .on_click(
                cx.listener(move |this, _, w, cx| this.open_remote(Some(index), false, w, cx)),
            )
            .on_drag(DragServer(index), move |_, _, _, cx| {
                let preview = Rc::new(ServerDragPreview {
                    source: index,
                    target: Cell::new(None),
                });
                let _ = client.update(cx, |this, cx| {
                    this.home_state.server_drag = Rc::downgrade(&preview);
                    cx.notify();
                });
                let (min, _, _, height) = layout.metrics();
                let size = group
                    .first_cell
                    .get()
                    .map_or_else(|| size(px(min), px(height)), |cell| cell.size);
                cx.new(|_| DragCard {
                    client: client.clone(),
                    preview,
                    layout,
                    size,
                })
            })
    }

    fn move_server(config: &mut AppConfig, source: usize, group: usize, visible: &[usize], slot: usize) {
        let servers = &mut config.favorites;
        if let Some(from) = visible.iter().position(|&i| i == source) {
            let to = slot.min(visible.len() - 1);
            let pairs = visible[from.min(to)..=from.max(to)].windows(2);
            if from < to {
                for pair in pairs {
                    servers.swap(pair[0], pair[1]);
                }
            } else {
                for pair in pairs.rev() {
                    servers.swap(pair[0], pair[1]);
                }
            }
        } else {
            let mut moved = servers.remove(source);
            moved.category_id = config.server_categories.get(group).map(|g| g.id.clone());
            let anchor = visible
                .get(slot)
                .copied()
                .or_else(|| visible.last().map(|i| i + 1))
                .unwrap_or(servers.len() + 1);
            servers.insert(anchor - usize::from(source < anchor), moved);
        }
    }
    fn group_header(
        &self,
        i: usize,
        count: usize,
        searching: bool,
        progress: f32,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ui.palette();
        let (accent, hover) = (p.accent, p.hover);
        let category = self.config.server_categories.get(i);
        let name = category
            .map(|c| c.name.clone())
            .unwrap_or_else(|| self.t("home.uncategorized"));
        let mut header = row().gap(px(4.)).rounded(px(8.)).child(
            row()
                .id(("category", i))
                .cursor_pointer()
                .h(px(32.))
                .gap(px(10.))
                .flex_1()
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .hover(move |d| d.text_color(rgb(accent)))
                .child(
                    icon("chevron-right", 16.)
                        .text_color(rgb(p.muted))
                        .transform(Transformation::rotate(percentage(progress * 0.25))),
                )
                .child(icon("folder", 17.).text_color(rgb(if category.is_some() {
                    p.accent
                } else {
                    p.muted
                })))
                .child(div().truncate().child(name))
                .child(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(12.))
                        .bg(rgb(p.hover))
                        .text_color(rgb(p.muted))
                        .text_size(px((self.font() - 2.).max(8.)))
                        .child(count.to_string()),
                )
                .child(div().flex_1().mx(px(8.)).h(px(1.)).bg(rgba(p.border)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if searching {
                        if !this.home_state.collapsed.insert(i) {
                            this.home_state.collapsed.remove(&i);
                        }
                    } else {
                        this.edit_catalog(
                            |config| {
                                if let Some(category) = config.server_categories.get_mut(i) {
                                    category.collapsed = !category.collapsed;
                                } else {
                                    config.uncategorized_collapsed =
                                        !config.uncategorized_collapsed;
                                }
                            },
                            cx,
                        );
                    }
                    cx.notify();
                })),
        );
        if category.is_some() {
            for (id, deleting) in [("pencil", false), ("trash-2", true)] {
                header = header.child(
                    self.icon_button((id, i), id, 15.)
                        .size(px(30.))
                        .text_color(rgb(p.muted))
                        .hover(move |d| {
                            d.bg(rgb(hover)).text_color(rgb(if deleting {
                                0xef4444
                            } else {
                                accent
                            }))
                        })
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.edit_category(Some(i), deleting, w, cx)
                        })),
                );
            }
        }
        header
    }

    pub fn home(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let width = f32::from(window.viewport_size().width);
        let narrow = width <= 900.;
        let p = self.ui.palette();
        let accent = p.accent;
        let query = self.search.read(cx).value().trim().to_lowercase();
        let searching = !query.is_empty();
        let categories = &self.config.server_categories;
        let has_headers = !categories.is_empty();
        let mut groups = vec![vec![]; categories.len() + 1];
        let mut category_index = HashMap::with_capacity(categories.len());
        for (index, category) in categories.iter().enumerate() {
            let matches = searching && category.name.to_lowercase().contains(&query);
            category_index
                .entry(category.id.as_str())
                .or_insert((index, matches));
        }
        for (index, server) in self.config.favorites.iter().enumerate() {
            let (i, category_matches) = server
                .category_id
                .as_deref()
                .and_then(|id| category_index.get(id).copied())
                .unwrap_or((categories.len(), false));
            if !searching
                || category_matches
                || [&server.name, &server.host, &server.user]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
            {
                groups[i].push(index);
            }
        }
        let count = groups.iter().map(Vec::len).sum();
        let layout = match self.config.server_card_size.as_str() {
            "medium" => Layout::Medium,
            "compact" => Layout::Compact,
            _ => Layout::Standard,
        };
        let (min, gap, _, _) = layout.metrics();
        let pad = if narrow { 24. } else { 40. };
        let cols = ((width.min(1280.) - 2. * pad + gap) / (min + gap))
            .floor()
            .max(1.) as u16;
        let drag = cx
            .has_active_drag()
            .then(|| self.home_state.server_drag.upgrade())
            .flatten();
        let target = drag.as_ref().and_then(|drag| drag.target.get());
        let height = px(match layout {
            Layout::Standard => {
                208.0_f32.max(190. + 1.2 * self.font() + 1.5 * (self.font() - 3.))
            }
            Layout::Medium => {
                116.0_f32.max(62. + 2.7 * self.font() + 1.5 * (self.font() - 3.))
            }
            Layout::Compact => 58.0_f32.max(26. + 2.2 * self.font()),
        });
        let placeholder = || {
            let (_, _, radius, _) = layout.metrics();
            drop_outline(div().min_h(height).rounded(px(radius)), accent)
        };
        let mut drop_zones = ServerDropZones {
            viewport: Cell::new(None),
            groups: Vec::new(),
            columns: usize::from(cols),
            gap: px(gap),
            has_headers,
        };
        let empty = || {
            center()
                .gap(px(10.))
                .min_h(px(68.))
                .rounded(px(12.))
                .border_1()
                .border_dashed()
                .border_color(rgba(p.border))
                .text_color(rgb(p.muted))
        };
        let mut content = column()
            .w_full()
            .max_w(px(1280.))
            .mx_auto()
            .px(px(pad))
            .pt(px(if narrow { 24. } else { 32. }))
            .pb(px(pad))
            .child(self.home_header(width, count, window, cx))
            .when(self.config_error, |d| d.child(self.t("gpui.issue")))
            .when_some(self.home_state.notice, |d, key| {
                d.child(div().text_color(rgb(0xef4444)).child(self.t(key)))
            })
            .when(count == 0 && searching, |d| {
                d.child(empty().child(self.t("home.noResults")))
            });
        for (i, servers) in groups.into_iter().enumerate() {
            if servers.is_empty() && searching {
                continue;
            }
            let category = categories.get(i);
            let folded = if searching {
                self.home_state.collapsed.contains(&i)
            } else {
                has_headers && category.map_or(self.config.uncategorized_collapsed, |c| c.collapsed)
            };
            let section_id = category.map_or_else(
                || ElementId::from("uncategorized-group"),
                |category| (ElementId::from("server-group"), category.id.clone()).into(),
            );
            let progress = if has_headers {
                spring(
                    (section_id.clone(), query.clone()),
                    if folded { 0.0_f32 } else { 1.0 },
                    Spring::new(Duration::from_millis(120)),
                    window,
                    cx,
                )
                .clamp(0., 1.)
            } else {
                1.
            };
            let group = Rc::new(DropGroup {
                index: i,
                categorized: category.is_some(),
                servers,
                bounds: Cell::new(None),
                first_cell: Cell::new(None),
            });
            let target = target.filter(|target| target.group == i);
            let mut section = column().id(section_id).py(px(12.)).flex_none();
            if has_headers {
                let header = self.group_header(i, group.servers.len(), searching, progress, cx);
                section = section.child(header.when(
                    target.is_some_and(|target| {
                        folded || target.header && !group.servers.is_empty()
                    }),
                    |header| {
                        header.relative().child(drop_outline(
                            div().absolute().top_0().left_0().size_full().rounded(px(8.)),
                            accent,
                        ))
                    },
                ));
            }
            if !folded || progress > 0. {
                let body = if group.servers.is_empty() && category.is_some() {
                    empty()
                        .when(target.is_some(), |zone| drop_outline(zone, accent))
                        .child(icon("folder-plus", 18.))
                        .child(self.t("home.dropHere"))
                } else {
                    let mut items = Cow::Borrowed(group.servers.as_slice());
                    let mut insert_at = target
                        .filter(|target| !target.header)
                        .map(|target| target.slot);
                    if let (Some(drag), Some(slot)) = (&drag, insert_at) {
                        let items = items.to_mut();
                        if let Some(from) = items.iter().position(|&index| index == drag.source) {
                            items.remove(from);
                        }
                        let slot = slot.min(items.len());
                        items.insert(slot, drag.source);
                        insert_at = Some(slot);
                    }
                    let mut grid = div()
                        .grid()
                        .grid_cols(cols)
                        .gap(px(gap))
                        .on_children_prepainted({
                            let group = group.clone();
                            move |bounds, _, _| {
                                if !folded {
                                    group.first_cell.set(bounds.first().copied());
                                }
                            }
                        });
                    for (slot, &index) in items.iter().enumerate() {
                        if insert_at == Some(slot) {
                            grid = grid.child(placeholder());
                        } else {
                            grid = grid.child(
                                self.server_card(index, layout, group.clone(), cx)
                                    .min_h(height)
                                    .when(
                                        drag.as_ref().is_some_and(|drag| drag.source == index),
                                        |card| card.opacity(0.3),
                                    ),
                            );
                        }
                    }
                    if category.is_none() {
                        grid = grid.child(
                            self.add_card(layout, cx)
                                .when(!items.is_empty(), |d| d.min_h(height)),
                        );
                    }
                    grid
                };
                section = if has_headers {
                    section.child(MotionReveal::new(
                        "category-body",
                        progress,
                        column().w_full().pt(px(14.)).child(body).into_any_element(),
                    ))
                } else {
                    section.child(body)
                };
            }
            content = content.child(section.on_prepaint({
                let group = group.clone();
                move |bounds, _, _| group.bounds.set(Some(bounds))
            }));
            drop_zones.groups.push(group);
        }
        let drop_zones = Rc::new(drop_zones);
        div()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .size_full()
                    .overflow_y_scrollbar()
                    .id("home")
                    .child(content),
            )
            .on_children_prepainted({
                let drag = self.home_state.server_drag.clone();
                let drop_zones = drop_zones.clone();
                move |bounds, window, cx| {
                    drop_zones.viewport.set(bounds.first().copied());
                    if cx.has_active_drag() && let Some(drag) = drag.upgrade() {
                        let target = drop_zones
                            .locate(window.mouse_position())
                            .map(|(_, target)| target);
                        if drag.target.replace(target) != target {
                            window.on_next_frame(|window, _| window.refresh());
                        }
                    }
                }
            })
            .on_drop(cx.listener(move |this, drag: &DragServer, window, cx| {
                let Some((group, target)) = drop_zones.locate(window.mouse_position()) else {
                    return;
                };
                let visible = &group.servers;
                let slot = target.slot.min(visible.len().saturating_sub(1));
                if drag.0 >= this.config.favorites.len() || visible.get(slot) == Some(&drag.0) {
                    return;
                }
                this.edit_catalog(
                    |config| Self::move_server(config, drag.0, target.group, visible, target.slot),
                    cx,
                );
            }))
    }

    fn edit_category(
        &mut self,
        index: Option<usize>,
        deleting: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = index
            .map(|i| self.config.server_categories[i].name.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(self.t("home.categoryName"))
                .validate(|value, _| value.chars().count() <= 80)
                .default_value(value)
        });
        cx.subscribe_in(&name, w, |this, _, event, w, cx| match event {
            InputEvent::PressEnter { .. } => this.confirm_category(w, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        if !deleting {
            name.update(cx, |s, cx| {
                s.focus(w, cx);
                s.select_all(w, cx);
            });
        }
        self.home_state.dialog = Some(CategoryDialog {
            index,
            deleting,
            name,
        });
        cx.notify();
    }

    fn category_name(&self, dialog: &CategoryDialog, cx: &App) -> (String, bool) {
        let name = dialog
            .name
            .read(cx)
            .value()
            .trim()
            .chars()
            .take(80)
            .collect::<String>();
        let normalized = name.to_lowercase();
        let duplicate = !dialog.deleting
            && (normalized == self.t("home.uncategorized").to_lowercase()
                || self
                    .config
                    .server_categories
                    .iter()
                    .enumerate()
                    .any(|(i, c)| Some(i) != dialog.index && c.name.to_lowercase() == normalized));
        (name, duplicate)
    }

    fn confirm_category(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.home_state.dialog else {
            return;
        };
        let (name, duplicate) = self.category_name(dialog, cx);
        if !dialog.deleting && (name.is_empty() || duplicate) {
            return;
        }
        let index = dialog.index;
        let deleting = dialog.deleting;
        if !self.edit_catalog(|config| {
            let categories = &mut config.server_categories;
            if let Some(i) = index {
                if deleting {
                    let removed = categories.remove(i);
                    for server in &mut config.favorites {
                        if server.category_id.as_ref() == Some(&removed.id) {
                            server.category_id = None;
                        }
                    }
                    config.uncategorized_collapsed = false;
                } else {
                    categories[i].name = name;
                }
            } else {
                categories.push(ServerCategory {
                    id: yassh_gpui::paths::new_uuid(),
                    name,
                    collapsed: false,
                });
            }
        }, cx) {
            return;
        }
        if index.is_none() {
            self.search.update(cx, |s, cx| s.set_value("", w, cx));
        }
        self.home_state.collapsed.clear();
        self.home_state.dialog = None;
        cx.notify();
    }
    pub fn dismiss_overlay(&mut self, cx: &mut Context<Self>) {
        self.dismiss_s3_dialog();
        self.home_state.header_add_menu = None;
        self.home_state.header_add_close = None;
        self.home_state.menu = None;
        self.home_state.forward_tab_menu = None;
        self.home_state.dialog = None;
        self.home_state.deleting_server = None;
        cx.notify();
    }
    pub fn home_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some((index, position)) = self.home_state.menu {
            return Some(self.server_menu(index, position, cx));
        }
        if let Some(index) = self.home_state.deleting_server {
            return Some(self.delete_server_dialog(index, cx));
        }
        if let Some((tab, position)) = self.home_state.forward_tab_menu
            && let Some(menu) = self.forward_tab_menu(tab, position, cx)
        {
            return Some(menu);
        }
        if self.page == Page::Home && self.home_state.dialog.is_none()
            && let Some(bounds) = self.home_state.header_add_menu
        {
            let p = self.ui.palette();
            let button = Self::button_with_colors(
                "header-add-s3",
                icon("box", 18.).text_color(rgb(p.accent)),
                rgb(p.surface),
                rgb(p.text),
                rgb(p.hover).into(),
            )
            .w(bounds.size.width)
            .h(bounds.size.height)
            .justify_start()
            .px(px(14.))
            .border_1()
            .border_color(rgba(p.border))
            .occlude()
            .shadow_lg()
            .child(self.t("s3.add"))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.home_state.header_add_menu = None;
                cx.notify();
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if *hovered {
                    this.home_state.header_add_close = None;
                } else {
                    this.schedule_header_add_close(cx);
                }
            }))
            .on_click(cx.listener(|this, _, w, cx| {
                this.home_state.header_add_menu = None;
                this.home_state.header_add_close = None;
                this.open_s3(None, true, w, cx);
            }));
            return Some(anchored()
                .position(bounds.bottom_left())
                .offset(point(px(0.), px(4.)))
                .snap_to_window_with_margin(px(8.))
                .child(button)
                .into_any_element());
        }
        let dialog = self.home_state.dialog.as_ref()?;
        let (name, duplicate) = self.category_name(dialog, cx);
        let deleting = dialog.deleting;
        let enabled = deleting || (!duplicate && !name.is_empty());
        let title = if deleting {
            "home.deleteCategory"
        } else if dialog.index.is_some() {
            "home.renameCategory"
        } else {
            "home.newCategory"
        };
        let confirm_button = if deleting {
            Self::button_with_colors(
                "save",
                self.t("common.delete"),
                rgb(0xef4444),
                rgb(0xffffff),
                rgb(0xdc2626).into(),
            )
        } else {
            self.button("save", self.t("common.save"), true)
        };
        let panel = self
            .surface()
            .w(px(420.))
            .rounded(px(16.))
            .p(px(24.))
            .shadow_lg()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(self.font() * 1.25))
                    .mb(px(18.))
                    .child(self.t(title)),
            )
            .when(deleting, |d| {
                d.child(self.t("home.confirmDelete").replace("{name}", &name))
            })
            .when(!deleting, |d| d.child(self.text_input(&dialog.name, 10.)))
            .when(duplicate, |d| {
                d.child(
                    div()
                        .mt(px(8.))
                        .text_color(rgb(0xef4444))
                        .child(self.t("home.duplicateCategory")),
                )
            })
            .when_some(self.home_state.notice, |d, key| {
                d.child(div().mt(px(8.)).text_color(rgb(0xef4444)).child(self.t(key)))
            })
            .child(
                row()
                    .justify_end()
                    .gap(px(10.))
                    .mt(px(22.))
                    .child(
                        self.button("cancel", self.t("common.cancel"), false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.home_state.dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        confirm_button
                            .when(!enabled, |d| d.opacity(0.6).cursor_default())
                            .when(enabled, |d| {
                                d.on_click(
                                    cx.listener(|this, _, w, cx| this.confirm_category(w, cx)),
                                )
                            }),
                    ),
            );
        Some(
            center()
                .absolute()
                .inset_0()
                .size_full()
                .occlude()
                .bg(rgba(0x00000073))
                .child(panel)
                .into_any_element(),
        )
    }

    fn schedule_header_add_close(&mut self, cx: &mut Context<Self>) {
        self.home_state.header_add_close = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(220)).await;
            let _ = view.update(cx, |this, cx| {
                this.home_state.header_add_menu = None;
                this.home_state.header_add_close = None;
                cx.notify();
            });
        }));
    }
}
