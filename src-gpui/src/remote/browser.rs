use super::*;

#[derive(Default, Copy, Clone, PartialEq)]
enum Sort {
    #[default]
    Name,
    Type,
    Size,
    Modified,
}

#[derive(Default)]
pub(super) struct Browser {
    hidden: bool,
    sort: Sort,
    descending: bool,
}

fn size_label(bytes: u64) -> String {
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

impl Remote {
    fn toggle_default_directory(
        &mut self,
        config: &mut AppConfig,
        w: &mut Window,
        cx: &mut Context<Client>,
    ) {
        if self.pending.is_some() || self.dir.path.is_empty() {
            return;
        }
        let current = self.profile(cx);
        let path = (current.sftp_default_directory.as_ref() != Some(&self.dir.path))
            .then(|| self.dir.path.clone());
        if let Some(server) = config.favorites.iter_mut().find(|s| **s == current) {
            server.sftp_default_directory = path.clone();
        }
        if let Some(server) = &mut self.saved {
            server.sftp_default_directory = path;
        } else {
            self.draft
                .directory
                .update(cx, |s, cx| s.set_value(path.unwrap_or_default(), w, cx));
        }
        cx.notify();
    }

    pub(super) fn file_browser(&self, c: &Client, cx: &Context<Client>) -> Div {
        let tab = self.tab;
        let dir = &self.dir;
        let p = c.ui.palette();
        let hover = p.hover;
        let has_hidden = dir.entries.iter().any(|e| e.filename.starts_with('.'));
        let active = self.profile(cx).sftp_default_directory.as_ref() == Some(&dir.path);
        let pinned_hint = format!(
            "{}\n{}",
            c.t(if active {
                "sftp.defaultDirectoryIsSet"
            } else {
                "sftp.setDefaultDirectory"
            }),
            dir.path
        );
        let hidden_hint = c.t(if self.browser.hidden {
            "sftp.hideHidden"
        } else {
            "sftp.showHidden"
        });
        let go =
            |path: String| cx.listener(move |this, _, w, cx| this.browse(tab, path.clone(), w, cx));
        let button = |id, name| {
            c.icon_button(id, name, 18.)
                .size(px(30.))
                .border_1()
                .border_color(rgba(p.border))
                .hover(move |d| d.bg(rgb(hover)))
        };
        let mut crumbs = row()
            .flex_1()
            .min_w_0()
            .overflow_x_scrollbar()
            .id("path")
            .px(px(10.))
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
            .p(px(10.))
            .gap(px(10.))
            .border_b_1()
            .border_color(rgba(p.border))
            .bg(rgba(0x00000005))
            .child(button("home-dir", "house").on_click(go(String::new())))
            .child(
                button("bookmark", "bookmark")
                    .when(active, |d| {
                        d.text_color(rgb(p.accent)).border_color(rgb(p.accent))
                    })
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(pinned_hint.clone()).build(w, cx)
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.remotes
                            .get_mut(&tab)
                            .unwrap()
                            .toggle_default_directory(&mut this.config, w, cx);
                    })),
            )
            .child(
                button("hidden", "eye")
                    .when(has_hidden || self.browser.hidden, |d| {
                        d.border_color(rgb(p.accent))
                    })
                    .when(self.browser.hidden, |d| {
                        d.text_color(rgb(p.accent)).bg(rgba((p.accent << 8) | 38))
                    })
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(hidden_hint.clone()).build(w, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let b = &mut this.remotes.get_mut(&tab).unwrap().browser;
                        b.hidden = !b.hidden;
                        cx.notify();
                    })),
            )
            .child(button("refresh", "refresh-cw").on_click(go(dir.path.clone())))
            .child(crumbs)
            .child(
                div()
                    .text_size(px(c.font() - 2.))
                    .text_color(rgb(p.muted))
                    .child(c.t("gpui.readOnly")),
            );
        let cell = |width: f32| {
            div()
                .px(px(10.))
                .min_w_0()
                .truncate()
                .when(width == 0., |d| d.flex_1())
                .when(width != 0., |d| d.w(px(width)))
        };
        let mut header = row()
            .py(px(10.))
            .pl(px(38.))
            .font_weight(FontWeight::BOLD)
            .border_b_1()
            .border_color(rgba(p.border));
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
        let line = |name: String, folder: bool| {
            row()
                .py(px(8.))
                .border_b_1()
                .border_color(rgba(p.border))
                .child(center().w(px(38.)).child(if folder {
                    icon("folder", 18.).text_color(rgb(0xd79921))
                } else {
                    icon("file", 18.).text_color(rgb(p.muted))
                }))
                .child(cell(0.).child(name))
        };
        let mut list = div()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .id(("entries", tab));
        if let Some((parent, _)) = dir.path.rsplit_once('/')
            && dir.path != "/"
        {
            list = list.child(
                line("..".into(), true)
                    .id("parent")
                    .font_weight(FontWeight::BOLD)
                    .cursor_pointer()
                    .hover(move |d| d.bg(rgb(hover)))
                    .on_click(go(if parent.is_empty() {
                        "/".into()
                    } else {
                        parent.to_owned()
                    })),
            );
        }
        let mut entries: Vec<_> = dir
            .entries
            .iter()
            .filter(|f| self.browser.hidden || !f.filename.starts_with('.'))
            .map(|f| {
                let attrs = f.target_attrs.unwrap_or(f.attrs);
                let folder = attrs.mode & 0o170000 == 0o040000;
                let kind = if folder {
                    c.t("sftp.folder")
                } else if f.attrs.mode & 0o170000 == 0o120000 {
                    c.t("sftp.link")
                } else if let Some((_, ext)) = f.filename.rsplit_once('.')
                    && ext.len() <= 4
                {
                    ext.to_uppercase()
                } else {
                    c.t("sftp.file")
                };
                (f, folder, kind, attrs.size, f.filename.to_lowercase())
            })
            .collect();
        entries.sort_by(|a, b| {
            b.1.cmp(&a.1).then_with(|| {
                let order = match self.browser.sort {
                    Sort::Name => a.4.cmp(&b.4),
                    Sort::Type => a.2.cmp(&b.2),
                    Sort::Size => a.3.cmp(&b.3),
                    Sort::Modified => a.0.attrs.mtime.cmp(&b.0.attrs.mtime),
                };
                if self.browser.descending {
                    order.reverse()
                } else {
                    order
                }
            })
        });
        if entries.is_empty() && self.pending.is_none() {
            list = list.child(
                center()
                    .py(px(24.))
                    .text_color(rgb(p.muted))
                    .child(c.t("sftp.empty")),
            );
        }
        for (i, (f, folder, kind, bytes, _)) in entries.into_iter().enumerate() {
            let modified = chrono::DateTime::from_timestamp(i64::from(f.attrs.mtime), 0)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%d.%m.%Y %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            list = list.child(
                line(f.filename.clone(), folder)
                    .id(("entry", i))
                    .hover(move |d| d.bg(rgb(hover)))
                    .child(cell(100.).opacity(0.7).child(kind))
                    .child(cell(140.).opacity(0.7).child(if folder {
                        "--".into()
                    } else {
                        size_label(bytes)
                    }))
                    .child(cell(180.).opacity(0.7).child(modified))
                    .when(folder, |d| {
                        d.cursor_pointer()
                            .on_click(go(utils::normalize_remote_path(&format!(
                                "{}/{}",
                                dir.path, f.filename
                            ))))
                    }),
            );
        }
        column()
            .min_h_0()
            .flex_1()
            .child(toolbar)
            .child(header)
            .child(list)
    }
}
