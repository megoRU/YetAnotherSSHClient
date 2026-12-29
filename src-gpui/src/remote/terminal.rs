use super::*;
use alacritty_terminal::{
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point as CellPoint, Side},
    selection::{Selection, SelectionType},
    term::{Config, Term, TermMode},
    vte::ansi::{CursorShape, CursorStyle, Processor},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

mod input;
mod links;
mod painting;
mod pty;
mod scrollbar;

const RIGHT_PADDING: Pixels = px(14.);
const SSH_MIN_VERTICAL_PADDING: Pixels = px(16.);
const SSH_TOP_PADDING: Pixels = px(10.);
const SSH_BOTTOM_PADDING: Pixels = px(14.);
const KEY_CONTEXT: &str = "YasshTerminal";

pub(crate) fn init_terminal_keys(cx: &mut App) {
    // Root переключает фокус до on_key_down. В терминале обе клавиши нужны PTY.
    cx.bind_keys([
        KeyBinding::new("tab", NoAction, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", NoAction, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct GridSize {
    cols: u16,
    rows: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.rows.into()
    }

    fn columns(&self) -> usize {
        self.cols.into()
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Geometry {
    bounds: Bounds<Pixels>,
    cell: Size<Pixels>,
    baseline: Pixels,
    grid: GridSize,
}

impl Geometry {
    fn fit_ssh_rows(
        bounds: &mut Bounds<Pixels>,
        cell_height: Pixels,
        scale: f32,
        bottom_padding: Pixels,
    ) -> u16 {
        // Число целых строк зависит только от общего минимального запаса.
        // Изменение желаемых отступов не должно выталкивать строку из PTY.
        let origin = (bounds.top() * scale).round();
        let height = (bounds.bottom() * scale).round() - origin;
        let row = (cell_height * scale).round().max(px(1.));
        let available = (height - (SSH_MIN_VERTICAL_PADDING * scale).round()).max(px(0.));
        let rows = ((available / row).floor() as u16).max(1);
        let used = (row * f32::from(rows)).min(height);
        // Если места мало, сжимаем оба отступа пропорционально. Остаток
        // меньше строки распределяем поровну между краями.
        let free = height - used;
        let target = SSH_TOP_PADDING + bottom_padding;
        let top = if free < target * scale {
            free * (SSH_TOP_PADDING / target)
        } else {
            SSH_TOP_PADDING * scale + (free - target * scale) / 2.
        };
        bounds.origin.y = (origin + top.round()) / scale;
        bounds.size.height = used / scale;
        rows
    }

    fn new(
        mut bounds: Bounds<Pixels>,
        cell: Size<Pixels>,
        baseline: Pixels,
        scale: f32,
        source: Source,
    ) -> Self {
        let grid = GridSize {
            cols: ((bounds.size.width / cell.width).floor() as u16).max(2),
            rows: match source {
                Source::Ssh => {
                    Self::fit_ssh_rows(&mut bounds, cell.height, scale, SSH_BOTTOM_PADDING)
                }
                Source::Local => ((bounds.size.height / cell.height).floor() as u16).max(1),
            },
        };
        bounds.origin = bounds.origin.map(|axis| (axis * scale).round() / scale);
        Self {
            bounds,
            cell,
            baseline,
            grid,
        }
    }

    fn cell_at(&self, position: Point<Pixels>, offset: usize, shift: Pixels) -> (CellPoint, Side) {
        let x = (position.x - self.bounds.origin.x) / self.cell.width;
        let y = (position.y - self.bounds.origin.y - shift) / self.cell.height;
        let first = if shift > px(0.) { -1 } else { 0 };
        let row = (y.floor() as i32).clamp(first, i32::from(self.grid.rows) - 1);
        let col = (x.floor() as usize).min(usize::from(self.grid.cols) - 1);
        let side = if x - col as f32 >= 0.5 {
            Side::Right
        } else {
            Side::Left
        };
        (CellPoint::new(Line(row - offset as i32), Column(col)), side)
    }
}

#[derive(Clone, Default)]
struct TerminalEvents(Rc<RefCell<Vec<Event>>>);

impl EventListener for TerminalEvents {
    fn send_event(&self, event: Event) {
        if matches!(
            event,
            Event::PtyWrite(_) | Event::ColorRequest(..) | Event::TextAreaSizeRequest(_)
        ) {
            self.0.borrow_mut().push(event);
        }
    }
}

pub(super) enum Status {
    Fitted,
    Ready,
    Ended { failed: bool },
    LocalExited(i32),
    LocalError(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Ssh,
    Local,
}

pub(super) struct Terminal {
    client: WeakEntity<Client>,
    tab: usize,
    source: Source,
    focus: FocusHandle,
    geometry: Option<Geometry>,
    settings: Config,
    term: Term<TerminalEvents>,
    parser: Processor,
    events: TerminalEvents,
    pty: Option<pty::Pty>,
    receiving: Option<Task<()>>,
    blinking: Option<Task<()>>,
    ready: bool,
    cursor_on: bool,
    selecting: bool,
    reported_mouse_press: bool,
    hovered_link: Option<links::HoveredLink>,
    pressed_link: Option<links::Link>,
    scroll_remainder: f32,
    history_motion: scrollbar::HistoryMotion,
    pending_scrollbar_offset: Rc<Cell<Option<Pixels>>>,
    marked: String,
}

impl EventEmitter<Status> for Terminal {}

impl Terminal {
    pub fn new(
        client: WeakEntity<Client>,
        tab: usize,
        source: Source,
        history: u32,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = Config {
            scrolling_history: history as usize,
            default_cursor_style: CursorStyle {
                shape: CursorShape::Block,
                blinking: true,
            },
            ..Default::default()
        };
        let events = TerminalEvents::default();
        let term = Term::new(
            settings.clone(),
            &GridSize { cols: 2, rows: 1 },
            events.clone(),
        );
        Self {
            client,
            tab,
            source,
            focus: cx.focus_handle(),
            geometry: None,
            settings,
            term,
            parser: Processor::new(),
            events,
            pty: None,
            receiving: None,
            blinking: None,
            ready: false,
            cursor_on: true,
            selecting: false,
            reported_mouse_press: false,
            hovered_link: None,
            pressed_link: None,
            scroll_remainder: 0.,
            history_motion: Default::default(),
            pending_scrollbar_offset: Rc::default(),
            marked: String::new(),
        }
    }

    pub fn is_fitted(&self) -> bool {
        self.geometry.is_some()
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn is_alternate(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        if let Some(geometry) = self.geometry {
            self.receiving = None;
            self.blinking = None;
            self.pty = None;
            self.ready = false;
            self.term = Term::new(self.settings.clone(), &geometry.grid, self.events.clone());
            self.parser = Processor::new();
            self.events.0.borrow_mut().clear();
            self.selecting = false;
            self.reported_mouse_press = false;
            self.scroll_remainder = 0.;
            self.history_motion = Default::default();
            self.pending_scrollbar_offset.set(None);
            self.cursor_on = true;
            self.marked.clear();
            self.hovered_link = None;
            self.pressed_link = None;
            cx.notify();
        }
    }

    fn layout(&mut self, geometry: Geometry, cx: &mut Context<Self>) {
        let previous = self.geometry.replace(geometry);
        let resized = previous.is_none_or(|old| old.grid != geometry.grid);
        if resized || previous.is_some_and(|old| old.cell.height != geometry.cell.height) {
            self.history_motion = Default::default();
        }
        if resized {
            self.term.resize(geometry.grid);
            if let Some(pty) = &self.pty {
                pty.size.send_replace(geometry.grid);
            }
            self.hovered_link = None;
            self.pressed_link = None;
        }
        if resized || (self.source == Source::Ssh && previous != Some(geometry)) {
            cx.notify();
        }
        if previous.is_none() {
            cx.emit(Status::Fitted);
        }
    }

    pub fn start(
        &mut self,
        runtime: &tokio::runtime::Handle,
        connection: Connection,
        initial_commands: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.start_pty(
            |size| pty::Pty::spawn(runtime, connection, size, initial_commands),
            window,
            cx,
        );
    }

    pub fn start_local(
        &mut self,
        runtime: &tokio::runtime::Handle,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.start_pty(|size| pty::Pty::spawn_local(runtime, size), window, cx);
    }

    fn start_pty(
        &mut self,
        spawn: impl FnOnce(GridSize) -> (pty::Pty, tokio::sync::mpsc::Receiver<pty::Output>),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(geometry) = self.geometry else {
            return;
        };
        if self.pty.is_some() {
            return;
        }
        let (pty, mut output) = spawn(geometry.grid);
        self.pty = Some(pty);
        self.receiving = Some(cx.spawn_in(window, async move |this, cx| {
            let mut messages = Vec::with_capacity(32);
            while output.recv_many(&mut messages, 32).await != 0 {
                let keep_receiving = this.update_in(cx, |this, window, cx| {
                    let ended = messages
                        .drain(..)
                        .any(|message| this.receive(message, window, cx));
                    cx.notify();
                    !ended
                });
                if !matches!(keep_receiving, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn receive(
        &mut self,
        message: pty::Output,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let status = match message {
            pty::Output::Opened => {
                let source = self.source;
                self.blinking = Some(cx.spawn_in(window, async move |this, cx| {
                    if source == Source::Ssh {
                        cx.background_executor()
                            .timer(Duration::from_millis(300))
                            .await;
                    }
                    if this
                        .update_in(cx, |this, _, cx| {
                            this.ready = true;
                            cx.emit(Status::Ready);
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(600))
                            .await;
                        if this
                            .update_in(cx, |this, window, cx| {
                                if window.is_window_active()
                                    && this.focus.is_focused(window)
                                    && this.term.grid().display_offset() == 0
                                    && this.term.mode().contains(TermMode::SHOW_CURSOR)
                                    && this.term.cursor_style().blinking
                                {
                                    this.cursor_on = !this.cursor_on;
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }));
                return false;
            }
            pty::Output::Data(data) => {
                self.apply_scrollbar_offset(window);
                self.parser.advance(&mut self.term, &data);
                if self.is_alternate()
                    || self.term.grid().display_offset() == self.term.grid().history_size()
                {
                    self.history_motion = Default::default();
                }
                self.cursor_on = true;
                if self.hovered_link.is_some() {
                    self.update_link_hover(Some(window.mouse_position()), cx);
                }
                self.reply_to_queries(window, cx);
                return false;
            }
            pty::Output::Ended { failed } => Status::Ended { failed },
            pty::Output::LocalExited(code) => Status::LocalExited(code),
            pty::Output::LocalError(error) => Status::LocalError(error),
        };
        self.ready = false;
        self.pty = None;
        self.blinking = None;
        self.hovered_link = None;
        cx.emit(status);
        true
    }

    fn reply_to_queries(&self, window: &Window, cx: &App) {
        if self.events.0.borrow().is_empty() {
            return;
        }
        let Some(pty) = &self.pty else { return };
        let Some(client) = self.client.upgrade() else {
            return;
        };
        for event in self.events.0.borrow_mut().drain(..) {
            let reply = match event {
                Event::PtyWrite(text) => text,
                Event::ColorRequest(index, reply) => {
                    let color = self.term.renderable_content().colors[index]
                        .unwrap_or_else(|| client.read(cx).ssh_palette(window).indexed_rgb(index));
                    reply(color)
                }
                Event::TextAreaSizeRequest(reply) => {
                    let Some(geometry) = self.geometry else {
                        continue;
                    };
                    reply(alacritty_terminal::event::WindowSize {
                        num_lines: geometry.grid.rows,
                        num_cols: geometry.grid.cols,
                        cell_width: f32::from(geometry.cell.width) as u16,
                        cell_height: f32::from(geometry.cell.height) as u16,
                    })
                }
                _ => continue,
            };
            let _ = pty.input.send(reply);
        }
    }

    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(pty) = &self.pty {
            let _ = pty.input.send(text);
            self.term.selection = None;
            self.pending_scrollbar_offset.set(None);
            self.history_motion = Default::default();
            self.term.scroll_display(Scroll::Bottom);
            self.cursor_on = true;
            cx.notify();
        }
    }
}

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.apply_scrollbar_offset(window);
        self.advance_history(window, cx);
        let Some(client) = self.client.upgrade() else {
            return div().id("ssh-terminal");
        };
        let client = client.read(cx);
        let theme = client.ssh_palette(window);
        let font_size = px(client.config.terminal_font_size.clamp(8, 32) as f32);
        let family = &client.config.terminal_font_name;
        let family = if client.ui.families.contains(family) {
            family.as_str()
        } else {
            "JetBrains Mono"
        };
        let mut font = font(family.to_owned());
        font.features = FontFeatures::disable_ligatures();
        font.fallbacks = Some(FontFallbacks::from_fonts(vec!["JetBrains Mono".into()]));
        let history = client.config.terminal_scrollback as usize;
        let source = self.source;
        let local = source == Source::Local;
        let highlight = (!local).then_some(client.config.keyword_highlighting);
        let sensitivity = f32::from(client.config.terminal_scroll_sensitivity);
        let context_menu = client.config.enable_terminal_context_menu;
        if self.settings.scrolling_history != history {
            self.settings.scrolling_history = history;
            self.term.set_options(self.settings.clone());
            self.history_motion = Default::default();
        }
        let link_tooltip = self.link_tooltip(client, window);
        let scrollbar = self.history_scrollbar(theme.foreground);
        let entity = cx.entity();
        let fitted = self.geometry;
        let focus = self.focus.clone();
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font);
        let scale = window.scale_factor();
        let advance = text_system
            .advance(font_id, font_size, 'W')
            .map_or(font_size * 0.6, |advance| advance.width);
        // Chromium округляет ascent и descent по отдельности при измерении
        // шрифта Canvas. xterm затем округляет высоту ячейки в пикселях экрана.
        let ascent = text_system.ascent(font_id, font_size).abs();
        let descent = text_system.descent(font_id, font_size).abs();
        let height = ascent.round() + descent.round();
        let cell = size(
            (advance * scale).floor().max(px(1.)) / scale,
            (height * scale).ceil().max(px(1.)) / scale,
        );
        // Атлас xterm рисует от идеографической базовой линии внизу ячейки.
        let baseline = cell.height - (descent * scale).round() / scale;
        div()
            .id("ssh-terminal")
            .size_full()
            .bg(rgb(theme.background))
            .pl(px(15.))
            .pr(RIGHT_PADDING)
            .when(local, |d| d.pt(px(10.)).pb(px(20.)))
            .overflow_hidden()
            .when(link_tooltip.is_some(), |div| div.cursor_pointer())
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::select_start))
            .on_mouse_move(cx.listener(Self::select_move))
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if !hovered {
                    this.update_link_hover(None, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::select_end))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::select_end))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event, window, cx| {
                    this.right_click(event, context_menu, window, cx);
                }),
            )
            .on_scroll(cx.listener(move |this, event, window, cx| {
                this.scroll(event, sensitivity, window, cx)
            }))
            .child(
                canvas(
                    {
                        let entity = entity.downgrade();
                        move |bounds, window, cx| {
                            let geometry = Geometry::new(bounds, cell, baseline, scale, source);
                            if fitted != Some(geometry) {
                                window.defer(cx, move |_, cx| {
                                    let _ = entity
                                        .update(cx, |terminal, cx| terminal.layout(geometry, cx));
                                });
                            }
                            geometry
                        }
                    },
                    move |_, geometry, window, cx| {
                        if !entity.read(cx).ready {
                            return;
                        }
                        let bounds = geometry.bounds;
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                        entity.update(cx, |terminal, _| {
                            let mask = (terminal.history_motion.shift > px(0.))
                                .then_some(ContentMask { bounds });
                            window.with_content_mask(mask, |window| {
                                terminal.paint_grid(
                                    geometry, theme, &font, font_size, highlight, window,
                                );
                            });
                        });
                    },
                )
                .size_full(),
            )
            .children(scrollbar)
            .children(link_tooltip)
    }
}

#[cfg(test)]
mod tests {
    use super::{Geometry, SSH_BOTTOM_PADDING, SSH_TOP_PADDING};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn ssh_padding_does_not_remove_a_row_when_space_is_tight() {
        for padding in [8., 9., 12., 14.] {
            let mut bounds = Bounds::new(point(px(0.), px(40.)), size(px(800.), px(516.)));
            let rows = Geometry::fit_ssh_rows(&mut bounds, px(20.), 1., px(padding));
            assert_eq!(rows, 25);
            assert_eq!(bounds.size.height, px(500.));
            assert!(bounds.top() > px(40.) && bounds.top() <= px(40.) + SSH_TOP_PADDING);
        }
    }

    #[test]
    fn ssh_does_not_jump_when_crossing_the_target_padding() {
        let target = px(500.) + SSH_TOP_PADDING + SSH_BOTTOM_PADDING;
        for height in [target - px(1.), target, target + px(1.)] {
            let mut bounds = Bounds::new(point(px(0.), px(0.)), size(px(800.), height));
            let rows = Geometry::fit_ssh_rows(&mut bounds, px(20.), 1., SSH_BOTTOM_PADDING);
            assert_eq!(rows, 25);
            let tolerance = (height - target).abs();
            assert!((bounds.top() - SSH_TOP_PADDING).abs() <= tolerance);
            assert!((height - bounds.bottom() - SSH_BOTTOM_PADDING).abs() <= tolerance);
        }
    }

    #[test]
    fn ssh_shares_unused_height_between_both_edges_at_fractional_dpi() {
        for scale in [1., 1.25, 1.5, 1.75] {
            for height in 490..540 {
                let mut bounds =
                    Bounds::new(point(px(0.), px(40.)), size(px(800.), px(height as f32)));
                let bottom = (bounds.bottom() * scale).round();
                let rows = Geometry::fit_ssh_rows(&mut bounds, px(20.), scale, SSH_BOTTOM_PADDING);
                let above = (bounds.top() * scale).round() - px(40.) * scale;
                let below = bottom - (bounds.bottom() * scale).round();
                assert!(above > px(0.) && below >= above);
                assert!(below - above <= (SSH_BOTTOM_PADDING - SSH_TOP_PADDING) * scale + px(1.));
                assert_eq!(bounds.size.height, px(20.) * f32::from(rows));
            }
        }
    }
}
