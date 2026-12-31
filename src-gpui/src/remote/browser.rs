use super::file_actions::{FileAction, FileDialog};
use super::*;
use gpui_base::{
    Align, ElementExt as _, InteractiveElementExt as _, Placement, Positioner, Scrollbar,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashSet,
    rc::Rc,
    time::Instant,
};

mod overlays;
mod transfers;
pub(crate) use transfers::{Transfer, TransferItem, TransferStatus};

const REFRESH_TURN_NS: u32 = 1_000_000_000;
const TOOLBAR_HEIGHT: Pixels = px(54.);

pub(crate) fn folder_drop_style(style: StyleRefinement, accent: u32) -> StyleRefinement {
    let accent = Hsla::from(rgb(accent));
    style
        .bg(accent.opacity(0.18))
        .border_color(accent)
        .shadow(vec![
            BoxShadow::new(px(0.), px(0.), accent)
                .spread_radius(px(2.))
                .inset(),
        ])
}

#[derive(Default, Copy, Clone, PartialEq)]
enum Sort {
    #[default]
    Name,
    Type,
    Size,
    Modified,
}

pub(super) struct Browser {
    hidden: bool,
    sort: Sort,
    descending: bool,
    pub(super) dialog: Option<FileDialog>,
    pub(super) editors: Vec<Arc<yassh_gpui::sftp::transfer::WatchedFile>>,
    menu: Option<Menu>,
    selected: Rc<HashSet<String>>,
    selection_anchor: Option<String>,
    list_focus: FocusHandle,
    list_scroll: UniformListScrollHandle,
    listing: RefCell<Option<Rc<Listing>>>,
    pub(super) transfers: Vec<Transfer>,
    loading_directory: bool,
    refreshing: bool,
    refresh_rotation: Option<RefreshRotation>,
    bookmark_hint: TooltipTarget,
    hidden_hint: TooltipTarget,
    hovered_hint: Option<ToolbarTooltip>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolbarTooltip {
    Bookmark,
    Hidden,
}

const TOOLBAR_TOOLTIPS: [ToolbarTooltip; 2] = [ToolbarTooltip::Bookmark, ToolbarTooltip::Hidden];

struct TooltipTarget {
    focus: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl TooltipTarget {
    fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }
}

type ToolbarAction = fn(&mut Client, usize, &mut Window, &mut Context<Client>);

#[derive(Clone)]
struct Menu {
    position: Point<Pixels>,
    entry: Option<files::FileEntry>,
}

#[derive(Clone, Copy)]
pub(crate) struct RefreshRotation {
    started_at: Instant,
    stop_at: Option<Instant>,
}

impl RefreshRotation {
    pub(crate) fn update(rotation: &mut Option<Self>, active: bool, cx: &App) {
        if cx.reduce_motion() {
            *rotation = None;
            return;
        }
        let now = cx.background_executor().now();
        if active {
            let started_at = rotation
                .filter(|rotation| rotation.is_running(now))
                .map_or(now, |rotation| rotation.started_at);
            *rotation = Some(Self {
                started_at,
                stop_at: None,
            });
        } else if let Some(rotation) = rotation
            && rotation.stop_at.is_none()
        {
            let position = rotation.position_in_turn(now);
            let remaining = (REFRESH_TURN_NS - position) % REFRESH_TURN_NS;
            rotation.stop_at = Some(now + Duration::from_nanos(u64::from(remaining)));
        }
    }

    fn is_running(self, now: Instant) -> bool {
        self.stop_at.is_none_or(|stop| now < stop)
    }

    fn position_in_turn(self, now: Instant) -> u32 {
        now.saturating_duration_since(self.started_at)
            .subsec_nanos()
    }
}

impl Browser {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            hidden: false,
            sort: Sort::default(),
            descending: false,
            dialog: None,
            editors: Vec::new(),
            menu: None,
            selected: Rc::default(),
            selection_anchor: None,
            list_focus: cx.focus_handle().tab_stop(true),
            list_scroll: UniformListScrollHandle::new(),
            listing: RefCell::default(),
            transfers: Vec::new(),
            loading_directory: false,
            refreshing: false,
            refresh_rotation: None,
            bookmark_hint: TooltipTarget::new(cx),
            hidden_hint: TooltipTarget::new(cx),
            hovered_hint: None,
        }
    }

    fn tooltip_target(&self, tooltip: ToolbarTooltip) -> &TooltipTarget {
        match tooltip {
            ToolbarTooltip::Bookmark => &self.bookmark_hint,
            ToolbarTooltip::Hidden => &self.hidden_hint,
        }
    }

    fn visible_tooltip(&self, window: &Window) -> Option<(ToolbarTooltip, Bounds<Pixels>)> {
        if self.dialog.is_some() || self.menu.is_some() {
            return None;
        }
        if window.last_input_was_keyboard()
            && let Some(tooltip) = TOOLBAR_TOOLTIPS
                .into_iter()
                .find(|&tooltip| self.tooltip_target(tooltip).focus.is_focused(window))
        {
            return Some((tooltip, self.tooltip_target(tooltip).bounds.get()));
        }
        self.hovered_hint.and_then(|tooltip| {
            let bounds = self.tooltip_target(tooltip).bounds.get();
            bounds
                .contains(&window.mouse_position())
                .then_some((tooltip, bounds))
        })
    }

    fn update_hovered_hint(&mut self, position: Option<Point<Pixels>>) -> bool {
        let hovered = position.and_then(|position| {
            TOOLBAR_TOOLTIPS.into_iter().find(|&tooltip| {
                self.tooltip_target(tooltip)
                    .bounds
                    .get()
                    .contains(&position)
            })
        });
        if self.hovered_hint == hovered {
            return false;
        }
        self.hovered_hint = hovered;
        true
    }

    pub(super) fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub(super) fn dismiss_menu(&mut self) {
        self.menu = None;
    }

    pub(super) fn clear_selection(&mut self) {
        self.selected = Rc::default();
        self.selection_anchor = None;
    }

    fn select_only(&mut self, name: String) {
        self.selected = Rc::new(HashSet::from([name.clone()]));
        self.selection_anchor = Some(name);
    }

    fn select_row(&mut self, name: &str, modifiers: Modifiers, navigation: &[NavigationRow]) {
        if modifiers.shift
            && let Some(anchor) = self.selection_anchor.as_ref()
            && let Some(start) = navigation.iter().position(|row| row.name == *anchor)
            && let Some(end) = navigation.iter().position(|row| row.name == name)
        {
            let range = navigation[start.min(end)..=start.max(end)]
                .iter()
                .map(|row| row.name.clone());
            if modifiers.control || modifiers.platform {
                Rc::make_mut(&mut self.selected).extend(range);
            } else {
                self.selected = Rc::new(range.collect());
            }
        } else if modifiers.control || modifiers.platform {
            let selected = Rc::make_mut(&mut self.selected);
            if !selected.remove(name) {
                selected.insert(name.to_owned());
            }
            self.selection_anchor = Some(name.to_owned());
        } else {
            self.select_only(name.to_owned());
        }
    }

    pub(super) fn focus_list(&self, window: &mut Window, cx: &mut App) {
        self.list_focus.focus(window, cx);
    }

    pub(super) fn reset_scroll(&mut self) {
        self.list_scroll = UniformListScrollHandle::new();
    }

    pub(super) fn set_directory_loading(&mut self, loading: bool, cx: &App) {
        self.loading_directory = loading;
        self.update_refresh_rotation(cx);
    }

    fn set_refreshing(&mut self, refreshing: bool, cx: &App) {
        self.refreshing = refreshing;
        self.update_refresh_rotation(cx);
    }

    fn update_refresh_rotation(&mut self, cx: &App) {
        RefreshRotation::update(
            &mut self.refresh_rotation,
            self.loading_directory || self.refreshing,
            cx,
        );
    }
}

pub(super) fn size_label(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1024. {
            break;
        }
        value /= 1024.;
        unit = next;
    }
    format!("{} {unit}", (value * 100.).round() / 100.)
}

struct NavigationRow {
    index: usize,
    name: String,
    directory: Option<String>,
}

struct FileRow {
    entry: usize,
    folder: bool,
    kind: SharedString,
    modified: OnceCell<String>,
    valid: bool,
    destination: Option<String>,
}

struct Listing {
    entries: Arc<[files::FileEntry]>,
    sort: Sort,
    descending: bool,
    hidden: bool,
    language: String,
    has_hidden: bool,
    parent: Option<String>,
    rows: Vec<FileRow>,
    navigation: Vec<NavigationRow>,
}

impl Listing {
    fn selected_deletions(&self, selected: &HashSet<String>) -> Vec<(String, bool)> {
        self.rows
            .iter()
            .filter(|row| row.valid)
            .map(|row| &self.entries[row.entry])
            .filter(|entry| selected.contains(&entry.filename))
            .map(|entry| {
                let directory = entry.attrs.mode & 0o170000 == 0o040000;
                (entry.filename.clone(), directory)
            })
            .collect()
    }
}

impl Client {
    fn activate_sftp_entry(
        &mut self,
        tab: usize,
        name: &str,
        directory: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = directory {
            self.browse(tab, path.to_owned(), w, cx);
        } else {
            self.start_file_action(tab, FileAction::Open(name.to_owned()), w, cx);
        }
    }

    fn toggle_sftp_hidden(&mut self, tab: usize, _: &mut Window, cx: &mut Context<Self>) {
        let browser = &mut self.remotes.get_mut(&tab).unwrap().browser;
        browser.hidden = !browser.hidden;
        if !browser.hidden {
            let visible = |name: &str| name == ".." || !name.starts_with('.');
            Rc::make_mut(&mut browser.selected).retain(|name| visible(name));
            if browser
                .selection_anchor
                .as_deref()
                .is_some_and(|name| !visible(name))
            {
                browser.selection_anchor = None;
            }
        }
        cx.notify();
    }

    fn refresh_sftp(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let remote = self.remotes.get_mut(&tab).unwrap();
        if remote.pending.is_some() || remote.browser.dialog.is_some() || remote.browser.refreshing
        {
            return;
        }
        remote.browser.set_refreshing(true, cx);
        let path = if remote.dir.path.is_empty() {
            remote
                .profile(cx)
                .sftp_default_directory
                .unwrap_or_default()
        } else {
            remote.dir.path.clone()
        };
        self.browse(tab, path, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(remote) = this.remotes.get_mut(&tab) {
                    remote.browser.set_refreshing(false, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Remote {
    fn listing(&self, c: &Client) -> Rc<Listing> {
        let dir = &self.dir;
        let mut cache = self.browser.listing.borrow_mut();
        if let Some(listing) = cache.as_ref()
            && Arc::ptr_eq(&listing.entries, &dir.entries)
            && listing.sort == self.browser.sort
            && listing.descending == self.browser.descending
            && listing.hidden == self.browser.hidden
            && listing.language == c.config.language
        {
            return listing.clone();
        }
        let parent = dir
            .path
            .rsplit_once('/')
            .filter(|_| dir.path != "/")
            .map(|(path, _)| {
                if path.is_empty() {
                    "/".to_owned()
                } else {
                    path.to_owned()
                }
            });
        let mut navigation = Vec::new();
        if let Some(path) = &parent {
            navigation.push(NavigationRow {
                index: 0,
                name: "..".into(),
                directory: Some(path.clone()),
            });
        }
        let folder_label = SharedString::from(c.t("sftp.folder"));
        let link_label = SharedString::from(c.t("sftp.link"));
        let file_label = SharedString::from(c.t("sftp.file"));
        let mut rows: Vec<_> = dir
            .entries
            .iter()
            .enumerate()
            .filter(|(_, f)| self.browser.hidden || !f.filename.starts_with('.'))
            .map(|(index, f)| {
                let attrs = f.target_attrs.unwrap_or(f.attrs);
                let folder = attrs.mode & 0o170000 == 0o040000;
                let kind = if folder {
                    folder_label.clone()
                } else if f.attrs.mode & 0o170000 == 0o120000 {
                    link_label.clone()
                } else if let Some((_, ext)) = f.filename.rsplit_once('.')
                    && ext.len() <= 4
                {
                    ext.to_uppercase().into()
                } else {
                    file_label.clone()
                };
                let valid = utils::valid_remote_filename(&f.filename);
                FileRow {
                    entry: index,
                    folder,
                    kind,
                    modified: OnceCell::new(),
                    valid,
                    destination: (folder && valid).then(|| {
                        utils::normalize_remote_path(&format!("{}/{}", dir.path, f.filename))
                    }),
                }
            })
            .collect();
        // По умолчанию readdir_for_browser уже вернул папки и файлы по имени.
        let entry = |row: &FileRow| &dir.entries[row.entry];
        let order = |a: &FileRow, b: &FileRow| {
            let (left, right) = if self.browser.descending {
                (b, a)
            } else {
                (a, b)
            };
            b.folder
                .cmp(&a.folder)
                .then_with(|| match self.browser.sort {
                    Sort::Name => std::cmp::Ordering::Equal,
                    Sort::Type => left.kind.cmp(&right.kind),
                    Sort::Size => {
                        let size = |f: &files::FileEntry| f.target_attrs.unwrap_or(f.attrs).size;
                        size(entry(left)).cmp(&size(entry(right)))
                    }
                    Sort::Modified => entry(left).attrs.mtime.cmp(&entry(right).attrs.mtime),
                })
        };
        if self.browser.sort != Sort::Name {
            rows.sort_by(order);
        } else if self.browser.descending {
            rows.sort_by_cached_key(|row| {
                (
                    !row.folder,
                    std::cmp::Reverse(entry(row).filename.to_lowercase()),
                )
            });
        }

        let first_entry = navigation.len();
        navigation.reserve(rows.len());
        for (index, row) in rows.iter().enumerate() {
            if row.valid {
                navigation.push(NavigationRow {
                    index: first_entry + index,
                    name: entry(row).filename.clone(),
                    directory: row.destination.clone(),
                });
            }
        }
        let listing = Rc::new(Listing {
            entries: dir.entries.clone(),
            sort: self.browser.sort,
            descending: self.browser.descending,
            hidden: self.browser.hidden,
            language: c.config.language.clone(),
            has_hidden: dir.entries.iter().any(|e| e.filename.starts_with('.')),
            parent,
            rows,
            navigation,
        });
        *cache = Some(listing.clone());
        listing
    }

    pub(super) fn file_browser(&self, c: &Client, window: &Window, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let dir = &self.dir;
        let p = c.ui.palette();
        let connected = matches!(self.phase, Phase::Ready(_));
        let show_files = connected && !dir.path.is_empty();
        let can_navigate = connected && self.pending.is_none() && self.browser.dialog.is_none();
        let editable = show_files && can_navigate;
        let hover = p.hover;
        let listing = self.listing(c);
        let has_hidden = listing.has_hidden;
        let active = show_files
            && self.saved.as_ref().map_or_else(
                || self.draft.directory.read(cx).value().trim() == dir.path,
                |server| server.sftp_default_directory.as_ref() == Some(&dir.path),
            );
        let updating = self.browser.loading_directory || self.browser.refreshing;
        let tooltip = self.browser.visible_tooltip(window);
        let go =
            |path: String| cx.listener(move |this, _, w, cx| this.browse(tab, path.clone(), w, cx));
        let button = |id| {
            let label = c.t(match id {
                "home-dir" => "sftp.homeDir",
                "bookmark" if active => "sftp.defaultDirectoryIsSet",
                "bookmark" => "sftp.setDefaultDirectory",
                "hidden" if self.browser.hidden => "sftp.hideHidden",
                "hidden" => "sftp.showHidden",
                _ => "sftp.refresh",
            });
            center()
                .id(id)
                .role(Role::Button)
                .aria_label(label.clone())
                .when(matches!(id, "home-dir" | "refresh"), |d| {
                    d.focusable().tab_stop(true).tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                    })
                })
                .focus_visible(|d| d.border_2().border_color(rgb(p.text)))
                .size(px(30.))
                .rounded(px(9.))
                .bg(rgb(p.hover))
                .cursor_pointer()
                .hover(move |d| d.bg(Hsla::from(rgb(hover)).blend(rgba(0xffffff15).into())))
        };
        let with_tooltip = |button: Stateful<Div>, tooltip, action: Option<ToolbarAction>| {
            let target = self.browser.tooltip_target(tooltip);
            let painted_bounds = target.bounds.clone();
            button
                .on_prepaint(move |rect, _, _| painted_bounds.set(rect))
                .when_some(action, |button, action| {
                    button
                        .track_focus(&target.focus)
                        .on_click(cx.listener(move |this, _, w, cx| action(this, tab, w, cx)))
                        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| {
                            if e.keystroke.key == "enter" || e.keystroke.key == "space" {
                                cx.stop_propagation();
                                action(this, tab, w, cx);
                            }
                        }))
                })
        };
        let update_hovered_hint =
            move |this: &mut Client, position: Option<Point<Pixels>>, cx: &mut Context<Client>| {
                if let Some(remote) = this.remotes.get_mut(&tab)
                    && remote.browser.update_hovered_hint(position)
                {
                    cx.notify();
                }
            };
        let mut crumbs = row()
            .flex_1()
            .min_w_0()
            .id("path")
            .overflow_x_scroll()
            .px(px(12.))
            .h(px(32.))
            .gap(px(4.));
        let mut path = String::new();
        let mut parts = std::iter::once("/")
            .chain(dir.path.split('/').filter(|s| !s.is_empty()))
            .enumerate()
            .peekable();
        while let Some((i, part)) = parts.next() {
            if i > 0 {
                path.push('/');
                path.push_str(part);
                crumbs = crumbs.child(icon("chevron-right", 14.).text_color(rgb(p.muted)));
            }
            let last = parts.peek().is_none();
            crumbs = crumbs.child(
                div()
                    .id(("crumb", i))
                    .flex_none()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .child(part.to_owned())
                    .when(last, |d| d.font_weight(FontWeight::BOLD))
                    .when(!last, |d| {
                        d.cursor_pointer()
                            .hover(move |d| d.bg(rgb(hover)))
                            .on_click(go(if i == 0 { "/".into() } else { path.clone() }))
                    }),
            );
        }
        let toolbar = row()
            .id(("sftp-toolbar", tab))
            .h(TOOLBAR_HEIGHT)
            .flex_none()
            .px(px(10.))
            .gap(px(10.))
            .border_b_1()
            .border_color(rgba(p.border))
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(move |this, hovered: &bool, w, cx| {
                update_hovered_hint(this, hovered.then(|| w.mouse_position()), cx);
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                update_hovered_hint(this, Some(event.position), cx);
            }))
            .child(
                button("home-dir")
                    .child(icon("house", 18.))
                    .when(can_navigate, |d| d.on_click(go(String::new())))
                    .when(!can_navigate, |d| d.opacity(0.55).cursor_default()),
            )
            .child(with_tooltip(
                button("bookmark")
                    .child(icon(
                        if active {
                            "bookmark-filled"
                        } else {
                            "bookmark"
                        },
                        18.,
                    ))
                    .when(active, |d| {
                        d.text_color(rgb(p.accent))
                            .border_1()
                            .border_color(rgb(p.accent))
                    })
                    .when(!editable, |d| d.opacity(0.55).cursor_default()),
                ToolbarTooltip::Bookmark,
                editable.then_some(Client::set_sftp_directory),
            ))
            .child(HiddenFilesButton {
                button: with_tooltip(
                    button("hidden"),
                    ToolbarTooltip::Hidden,
                    Some(Client::toggle_sftp_hidden),
                ),
                shown: self.browser.hidden,
                has_hidden,
                accent: p.accent,
                background: p.hover,
            })
            .child(
                button("refresh")
                    .child(RefreshIcon(
                        self.browser.refresh_rotation.filter(|_| show_files),
                    ))
                    .when(can_navigate && !updating, |d| {
                        d.on_click(cx.listener(move |this, _, w, cx| {
                            this.refresh_sftp(tab, w, cx);
                        }))
                    })
                    .when(!can_navigate || updating, |d| d.cursor_default())
                    .when(!can_navigate && !show_files, |d| d.opacity(0.55)),
            )
            .child(crumbs)
            .child(
                c.button("sftp.upload", icon("upload", 17.), true)
                    .h(px(32.))
                    .child(c.t("sftp.upload"))
                    .when(!editable, |d| d.opacity(0.5).cursor_default())
                    .when(editable, |d| {
                        d.on_click(cx.listener(move |this, _, w, cx| {
                            this.start_file_action(tab, FileAction::Upload, w, cx);
                        }))
                    }),
            );
        let cell = |width: f32| {
            div()
                .px(px(9.))
                .min_w_0()
                .truncate()
                .when(width == 0., |d| d.flex_1())
                .when(width != 0., |d| {
                    d.w(px(width)).max_w(relative(0.23)).flex_shrink_0()
                })
        };
        let mut header = row()
            .h(px(41.))
            .flex_none()
            .mr(Scrollbar::width())
            .font_weight(FontWeight::BOLD)
            .border_b_1()
            .border_color(rgba(p.border))
            .child(div().w(px(39.)).flex_none());
        for (sort, key, width) in [
            (Sort::Name, "sftp.name", 0.),
            (Sort::Type, "sftp.type", 100.),
            (Sort::Size, "sftp.size", 140.),
            (Sort::Modified, "sftp.modified", 180.),
        ] {
            header = header.child(
                cell(width)
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .id(key)
                    .cursor_pointer()
                    .child(c.t(key))
                    .when(self.browser.sort == sort, |d| {
                        d.child(icon(
                            if self.browser.descending {
                                "chevron-down"
                            } else {
                                "chevron-up"
                            },
                            14.,
                        ))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let b = &mut this.remotes.get_mut(&tab).unwrap().browser;
                        b.descending = b.sort == sort && !b.descending;
                        b.sort = sort;
                        cx.notify();
                    })),
            );
        }
        let (border, muted) = (p.border, p.muted);
        let drop_highlight = p.accent;
        let selected = self.browser.selected.clone();
        let first_entry = usize::from(listing.parent.is_some());
        let count = first_entry + listing.rows.len();
        let visible = listing.clone();
        #[cfg(windows)]
        let drag_directory = dir.path.clone();
        let render_items = cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
            let line = |name: String, folder: bool| {
                row()
                    .w_full()
                    .h(px(40.))
                    .flex_none()
                    .border_b_1()
                    .border_color(rgba(border))
                    .child(center().w(px(39.)).child(if folder {
                        icon("folder", 18.).text_color(rgb(0xf59e0b))
                    } else {
                        icon("file", 18.).text_color(rgb(muted))
                    }))
                    .child(cell(0.).child(name))
            };
            let select_row = |name: String, destination: Option<String>| {
                let listing = visible.clone();
                cx.listener(move |this, event: &ClickEvent, w, cx| {
                    cx.stop_propagation();
                    let browser = &mut this.remotes.get_mut(&tab).unwrap().browser;
                    browser.focus_list(w, cx);
                    let modifiers = event.modifiers();
                    let open = event.click_count() == 2
                        && !modifiers.shift && !modifiers.control && !modifiers.platform
                        && browser.selected.len() == 1 && browser.selected.contains(&name);
                    browser.select_row(&name, modifiers, &listing.navigation);
                    cx.notify();
                    if open {
                        this.activate_sftp_entry(tab, &name, destination.as_deref(), w, cx);
                    }
                })
            };

            range
                .map(|index| {
                    if index < first_entry {
                        return line("..".into(), true)
                            .id(("sftp-parent", tab))
                            .font_weight(FontWeight::BOLD)
                            .when(selected.contains(".."), |d| d.bg(rgb(hover)))
                            .hover(move |d| d.bg(rgb(hover)))
                            .when(editable, |d| {
                                d.cursor_pointer()
                                    .on_click(select_row("..".into(), visible.parent.clone()))
                            })
                            .into_any_element();
                    }
                    let row = &visible.rows[index - first_entry];
                    let f = &visible.entries[row.entry];
                    let folder = row.folder;
                    let valid_component = row.valid;
                    let selected = selected.contains(&f.filename);
                    let modified = row.modified.get_or_init(|| {
                        chrono::DateTime::from_timestamp(i64::from(f.attrs.mtime), 0)
                            .map(|d| {
                                d.with_timezone(&chrono::Local)
                                    .format("%d.%m.%Y %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default()
                    });

                    let entry = line(f.filename.clone(), folder)
                        .id(SharedString::from(f.filename.clone()));
                    #[cfg(windows)]
                    let entry = entry.when(editable && valid_component, |d| {
                        let owner = cx.entity().downgrade();
                        let directory = drag_directory.clone();
                        d.on_drag(f.filename.clone(), move |name, _, w, cx| {
                            if let Some(client) = owner.upgrade()
                                && let Some(remote) = client.read(cx).remotes.get(&tab)
                                && remote.dir.path == directory
                                && remote.pending.is_none()
                                && remote.browser.dialog.is_none()
                                && let Phase::Ready(connection) = &remote.phase
                            {
                                let names = if remote.browser.selected.contains(name) {
                                    remote
                                        .dir
                                        .entries
                                        .iter()
                                        .map(|entry| &entry.filename)
                                        .filter(|name| remote.browser.selected.contains(*name))
                                        .cloned()
                                        .collect()
                                } else {
                                    vec![name.clone()]
                                };
                                let files = crate::drag_out::RemoteFiles::Sftp {
                                    connection: connection.clone(),
                                    directory: directory.clone(),
                                    names,
                                };
                                crate::drag_out::start(tab, files, owner.clone(), w, cx);
                            }
                            cx.new(|_| EmptyView)
                        })
                    });
                    entry
                        .when(selected, |d| d.bg(rgb(hover)))
                        .hover(move |d| d.bg(rgb(hover)))
                        .child(cell(100.).text_color(rgb(muted)).child(row.kind.clone()))
                        .child(cell(140.).text_color(rgb(muted)).child(if folder {
                            "--".into()
                        } else {
                            size_label(f.target_attrs.unwrap_or(f.attrs).size)
                        }))
                        .child(cell(180.).text_color(rgb(muted)).child(modified.clone()))
                        .when_some(row.destination.clone().filter(|_| editable), |d, path| {
                            d.drag_over::<ExternalPaths>(move |d, _, _, _| {
                                folder_drop_style(d, drop_highlight)
                            })
                            .on_drop(cx.listener(
                                move |this, paths: &ExternalPaths, w, cx| {
                                    this.drop_external_files(tab, &path, paths, w, cx);
                                },
                            ))
                        })
                        .when(editable && valid_component, |d| {
                            let entry = f.clone();
                            d.on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    let browser = &mut this.remotes.get_mut(&tab).unwrap().browser;
                                    browser.focus_list(w, cx);
                                    if !browser.selected.contains(&entry.filename) {
                                        browser.select_only(entry.filename.clone());
                                    }
                                    browser.menu = Some(Menu {
                                        position: e.position,
                                        entry: Some(entry.clone()),
                                    });
                                    cx.notify();
                                }),
                            )
                        })
                        .when(editable && valid_component, |d| {
                            d.cursor_pointer()
                                .on_click(select_row(f.filename.clone(), row.destination.clone()))
                        })
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        });
        let empty = listing.rows.is_empty() && !dir.path.is_empty() && self.pending.is_none();
        let list = column()
            .flex_1()
            .min_h_0()
            .pr(Scrollbar::width())
            .id(("entries", tab))
            .track_focus(&self.browser.list_focus)
            .when(editable, |d| {
                let path = dir.path.clone();
                d.on_drop(cx.listener(move |this, paths: &ExternalPaths, w, cx| {
                    this.drop_external_files(tab, &path, paths, w, cx);
                }))
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                let browser = &mut this.remotes.get_mut(&tab).unwrap().browser;
                browser.focus_list(w, cx);
                browser.clear_selection();
                cx.notify();
            }))
            .when(editable, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                        let browser = &mut this.remotes.get_mut(&tab).unwrap().browser;
                        browser.focus_list(w, cx);
                        browser.menu = Some(Menu {
                            position: e.position,
                            entry: None,
                        });
                        cx.notify();
                    }),
                )
            })
            .child(
                uniform_list(("sftp-rows", tab), count, render_items)
                    .track_scroll(&self.browser.list_scroll)
                    .id(("sftp-rows", tab))
                    .lock_scroll_axis()
                    .w_full()
                    .min_h_0()
                    .when(!empty, |d| d.flex_1())
                    .when(empty, |d| d.h(px(40. * count as f32))),
            )
            .when(empty, |d| {
                d.child(
                    center()
                        .py(px(24.))
                        .text_color(rgb(muted))
                        .child(c.t("sftp.empty")),
                )
            });
        let list = list.on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
            let navigation = &listing.navigation;
            let Some(remote) = this.remotes.get_mut(&tab) else {
                return;
            };
            let browser = &mut remote.browser;
            if remote.pending.is_some()
                || browser.dialog.is_some()
                || browser.menu.is_some()
                || navigation.is_empty()
            {
                return;
            }
            let modifiers = event.keystroke.modifiers;
            if modifiers.control || modifiers.alt || modifiers.platform || modifiers.shift {
                return;
            }
            let selected = navigation
                .iter()
                .position(|row| browser.selection_anchor.as_ref() == Some(&row.name));
            let next = match event.keystroke.key.as_str() {
                "up" => selected.map_or(0, |index| index.saturating_sub(1)),
                "down" => selected.map_or(0, |index| (index + 1).min(navigation.len() - 1)),
                "delete" => {
                    if !browser.selected.is_empty() {
                        let entries = listing.selected_deletions(&browser.selected);
                        cx.stop_propagation();
                        this.start_file_action(tab, FileAction::Delete(entries), w, cx);
                    }
                    return;
                }
                "enter" => {
                    if browser.selected.len() == 1 && let Some(row) = selected
                        .map(|index| &navigation[index])
                        .filter(|row| browser.selected.contains(&row.name))
                    {
                        cx.stop_propagation();
                        this.activate_sftp_entry(tab, &row.name, row.directory.as_deref(), w, cx);
                    }
                    return;
                }
                _ => return,
            };
            cx.stop_propagation();
            browser.select_only(navigation[next].name.clone());
            browser
                .list_scroll
                .scroll_to_item(navigation[next].index, ScrollStrategy::Nearest);
            cx.notify();
        }));
        let feedback = self
            .error
            .as_ref()
            .filter(|_| self.browser.dialog.is_none());
        let content = show_files.then(|| {
            column()
                .min_h_0()
                .flex_1()
                .child(header)
                .when_some(feedback, |d, error| {
                    d.child(
                        div()
                            .px(px(12.))
                            .py(px(8.))
                            .text_color(rgb(0xef4444))
                            .child(c.t(error)),
                    )
                })
                .child(
                    column()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(list)
                        .child(Scrollbar::vertical(&self.browser.list_scroll)),
                )
        });
        let monitor = c.ssh_monitor.as_ref().filter(|monitor| monitor.tab == tab);
        div()
            .relative()
            .flex()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .child(
                column()
                    .h_full()
                    .min_h_0()
                    .min_w_0()
                    .flex_1()
                    .child(toolbar)
                    .children(content)
                    .children(monitor.map(|monitor| monitor.view.clone()))
                    .when(!show_files, |d| d.child(self.sftp_connection_panel(c, cx))),
            )
            .child(c.transfer_panel(tab, &self.browser.transfers, cx))
            .when_some(self.browser.menu.as_ref(), |d, menu| {
                d.child(self.file_menu(c, menu, cx))
            })
            .when_some(tooltip, |d, (kind, bounds)| {
                let (title, path, align, width) = match kind {
                    ToolbarTooltip::Bookmark => (
                        c.t(if active {
                            "sftp.defaultDirectoryIsSet"
                        } else {
                            "sftp.setDefaultDirectory"
                        }),
                        Some(dir.path.clone()),
                        Align::Start,
                        380.,
                    ),
                    ToolbarTooltip::Hidden => (
                        c.t(if self.browser.hidden {
                            "sftp.hideHidden"
                        } else {
                            "sftp.showHidden"
                        }),
                        None,
                        Align::Center,
                        240.,
                    ),
                };
                let hint = c
                    .surface()
                    .bg(rgb(p.background))
                    .rounded(px(9.))
                    .px(px(12.))
                    .py(px(10.))
                    .max_w(px(width))
                    .text_size(px(c.small_font(1.)))
                    .line_height(relative(1.4))
                    .shadow_lg()
                    .child(
                        div()
                            .when(path.is_some(), |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(title),
                    )
                    .when_some(path, |d, path| {
                        d.child(div().mt(px(3.)).text_color(rgb(p.muted)).child(path))
                    });
                d.child(deferred(
                    Positioner::side(bounds)
                        .placement(Placement::Bottom)
                        .align(align)
                        .offset(px(10.))
                        .margin(px(8.))
                        .child(hint),
                ))
            })
    }
}

#[derive(IntoElement)]
pub(crate) struct RefreshIcon(pub(crate) Option<RefreshRotation>);

impl RenderOnce for RefreshIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon = icon("refresh-cw", 18.);
        let now = cx.background_executor().now();
        if let Some(rotation) = self.0
            && !cx.reduce_motion()
            && rotation.is_running(now)
        {
            window.request_animation_frame();
            let turn = rotation.position_in_turn(now) as f32 / REFRESH_TURN_NS as f32;
            return icon.transform(Transformation::rotate(percentage(turn)));
        }
        icon
    }
}

#[derive(IntoElement)]
struct HiddenFilesButton {
    button: Stateful<Div>,
    shown: bool,
    has_hidden: bool,
    accent: u32,
    background: u32,
}

impl RenderOnce for HiddenFilesButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let opacity = gpui_base::transition(
            "sftp-hidden-opacity",
            if self.has_hidden && self.shown { 1. } else { 0. },
            gpui_base::Transition::new(Duration::from_millis(200)),
            window,
            cx,
        );
        let accent = Hsla::from(rgb(self.accent));
        self.button
            .when(self.has_hidden, |d| {
                let fill = Hsla::from(rgb(self.background)).blend(accent.opacity(0.15 * opacity));
                d.border_1()
                    .border_color(accent)
                    .bg(fill)
                    .hover(move |d| d.bg(fill.blend(rgba(0xffffff15).into())))
                    .shadow(vec![
                        BoxShadow::new(px(0.), px(0.), accent.opacity(0.3 + 0.2 * opacity))
                            .blur_radius(px(4. + 4. * opacity)),
                    ])
            })
            .child(icon("eye", 18.))
    }
}
