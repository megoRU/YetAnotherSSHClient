use super::*;
use crate::remote::{
    OverwritePrompt,
    browser::{RefreshIcon, RefreshRotation, Transfer, folder_drop_style},
    connection_diagram, connection_spinner,
};
use gpui_base::{InteractiveElementExt as _, Scrollbar};
use std::{
    cell::RefCell,
    collections::HashMap,
    future::Future,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use yassh_gpui::{
    config::{S3Settings, SshConfig},
    s3::{self, Entry, Kind, Location, Storage},
    sftp::transfer::Direction,
};

mod upload;

struct Draft {
    name: Entity<InputState>,
    endpoint: Entity<InputState>,
    region: Entity<InputState>,
    access: Entity<InputState>,
    secret: Entity<InputState>,
    bucket: Entity<InputState>,
    category: String,
    path_style: bool,
    favorite: bool,
}

enum Dialog {
    Folder(Entity<InputState>),
    Delete(Entry),
}

struct EntryMenu {
    position: Point<Pixels>,
    entry: Entry,
}

#[derive(Default)]
struct Listing {
    entries: Arc<Vec<Entry>>,
    modified: RefCell<HashMap<usize, SharedString>>,
}

impl Listing {
    fn modified(&self, index: usize) -> SharedString {
        self.modified
            .borrow_mut()
            .entry(index)
            .or_insert_with(|| {
                chrono::DateTime::parse_from_rfc3339(&self.entries[index].modified)
                    .ok()
                    .map(|date| {
                        date.with_timezone(&chrono::Local)
                            .format("%d.%m.%Y %H:%M")
                            .to_string()
                            .into()
                    })
                    .unwrap_or_default()
            })
            .clone()
    }
}

pub struct S3Tab {
    draft: Draft,
    original: Option<SshConfig>,
    storage: Option<Storage>,
    location: Location,
    listing: Rc<Listing>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    show_connection: bool,
    pending: Option<tokio::task::AbortHandle>,
    refresh_rotation: Option<RefreshRotation>,
    pub(super) transfers: Vec<Transfer>,
    status: &'static str,
    error: Option<String>,
    dialog: Option<Dialog>,
    pub(super) overwrite: Option<OverwritePrompt>,
    menu: Option<EntryMenu>,
}

impl Drop for S3Tab {
    fn drop(&mut self) {
        if let Some(task) = &self.pending {
            task.abort();
        }
    }
}

async fn wait_for_cancel(transfer: &Transfer) {
    let mut timer = tokio::time::interval(Duration::from_millis(100));
    while !transfer.cancelled.load(Ordering::Relaxed) {
        timer.tick().await;
    }
}

impl Draft {
    fn profile(&self, cx: &App, original: Option<&SshConfig>) -> SshConfig {
        let value = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        let secret = self.secret.read(cx).value().to_string();
        SshConfig {
            id: original
                .and_then(|server| server.id.clone())
                .or_else(|| Some(yassh_gpui::paths::new_uuid())),
            name: value(&self.name),
            host: value(&self.endpoint),
            user: value(&self.access),
            category_id: (!self.category.is_empty()).then(|| self.category.clone()),
            port: 443,
            password: (!secret.is_empty()).then_some(secret),
            s3: Some(S3Settings {
                region: value(&self.region),
                bucket: value(&self.bucket),
                path_style: self.path_style,
            }),
            ..Default::default()
        }
    }

    fn can_save(&self, cx: &App) -> bool {
        !self.endpoint.read(cx).value().trim().is_empty()
    }

    fn can_connect(&self, original: Option<&SshConfig>, cx: &App) -> bool {
        let bucket = self.bucket.read(cx).value();
        let region = self.region.read(cx).value();
        let access = self.access.read(cx).value();
        s3::valid_endpoint(self.endpoint.read(cx).value().trim())
            && !region.trim().is_empty()
            && region
                .trim()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !access.trim().is_empty()
            && access
                .trim()
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b',' && b != b'/')
            && (bucket.trim().is_empty() || s3::valid_bucket(bucket.trim()))
            && (!self.secret.read(cx).value().is_empty() || original.is_some())
    }
}

impl Client {
    pub fn open_s3(
        &mut self,
        original: Option<SshConfig>,
        edit: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.next_tab;
        self.next_tab += 1;
        let form = self.new_s3_tab(tab, original, w, cx);
        self.s3_tabs.insert(tab, form);
        self.page = Page::Remote(tab);
        if !edit {
            self.connect_s3(tab, w, cx);
        }
        cx.notify();
    }

    pub(super) fn new_s3_tab(
        &self,
        tab: usize,
        original: Option<SshConfig>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> S3Tab {
        let settings = original.as_ref().and_then(|server| server.s3.as_ref());
        let draft = Draft {
            name: input(
                original
                    .as_ref()
                    .map(|s| s.name.clone())
                    .unwrap_or_default(),
                false,
                w,
                cx,
            ),
            endpoint: input(
                original
                    .as_ref()
                    .map(|s| s.host.clone())
                    .unwrap_or_default(),
                false,
                w,
                cx,
            ),
            region: input(
                settings.map(|s| s.region.clone()).unwrap_or_default(),
                false,
                w,
                cx,
            ),
            bucket: input(
                settings.map(|s| s.bucket.clone()).unwrap_or_default(),
                false,
                w,
                cx,
            ),
            path_style: settings.is_some_and(|s| s.path_style),
            access: input(
                original
                    .as_ref()
                    .map(|s| s.user.clone())
                    .unwrap_or_default(),
                false,
                w,
                cx,
            ),
            secret: input(String::new(), true, w, cx),
            category: original
                .as_ref()
                .and_then(|s| s.category_id.clone())
                .unwrap_or_default(),
            favorite: true,
        };
        draft.endpoint.update(cx, |field, cx| {
            field.set_placeholder("https://s3.twcstorage.ru", w, cx)
        });
        draft
            .region
            .update(cx, |field, cx| field.set_placeholder("ru-1", w, cx));
        for field in [
            &draft.name,
            &draft.endpoint,
            &draft.region,
            &draft.bucket,
            &draft.access,
            &draft.secret,
        ] {
            cx.subscribe(field, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
        }
        cx.subscribe_in(&draft.secret, w, move |this, _, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && this.page == Page::Remote(tab)
                && this.s3_tabs.get(&tab).is_some_and(|s| s.storage.is_none())
            {
                this.connect_s3(tab, w, cx);
            }
        })
        .detach();
        let placeholder = self.t(if original.is_some() {
            "s3.savedSecret"
        } else {
            "s3.secret"
        });
        draft
            .secret
            .update(cx, |field, cx| field.set_placeholder(placeholder, w, cx));
        S3Tab {
            draft,
            original,
            storage: None,
            location: Location::default(),
            listing: Rc::default(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            show_connection: false,
            pending: None,
            refresh_rotation: None,
            transfers: Vec::new(),
            status: "common.loading",
            error: None,
            dialog: None,
            overwrite: None,
            menu: None,
        }
    }

    pub(super) fn close_s3(&mut self, tab: usize) -> bool {
        self.s3_tabs.remove(&tab).is_some()
    }

    pub(super) fn dismiss_s3_dialog(&mut self) {
        if let Page::Remote(tab) = self.page
            && let Some(state) = self.s3_tabs.get_mut(&tab)
        {
            state.dialog = None;
            state.menu = None;
        }
    }

    fn save_s3_profile(
        &mut self,
        mut server: SshConfig,
        original: Option<&SshConfig>,
        cx: &mut Context<Self>,
    ) -> Option<SshConfig> {
        if original.is_some_and(|original| {
            !self
                .config
                .favorites
                .iter()
                .any(|server| catalog::same_server(server, original))
        }) {
            self.home_state.notice = Some("gpui.catalogConflict");
            self.notify_error("common.error", "gpui.catalogConflict", cx);
            return None;
        }
        let saved = self.edit_catalog(
            |config| {
                if let Some(existing) = original.and_then(|original| {
                    config
                        .favorites
                        .iter_mut()
                        .find(|server| catalog::same_server(server, original))
                }) {
                    if original.is_some_and(|original| original.category_id == server.category_id) {
                        server.category_id.clone_from(&existing.category_id);
                    }
                    *existing = server.clone();
                } else {
                    config.favorites.push(server.clone());
                }
            },
            cx,
        );
        if saved {
            server.password = None;
            Some(server)
        } else {
            None
        }
    }

    fn save_s3(&mut self, tab: usize, cx: &mut Context<Self>) {
        let state = &self.s3_tabs[&tab];
        if state.pending.is_some() || !state.draft.can_save(cx) {
            return;
        }
        let original = state.original.clone();
        let profile = state.draft.profile(cx, original.as_ref());
        if self
            .save_s3_profile(profile, original.as_ref(), cx)
            .is_some()
        {
            self.close_remote(tab, cx);
        } else if let Some(state) = self.s3_tabs.get_mut(&tab) {
            state.error = Some(
                self.home_state
                    .notice
                    .unwrap_or("gpui.catalogSaveError")
                    .into(),
            );
            cx.notify();
        }
    }

    fn s3_request<T: Send + 'static>(
        &mut self,
        tab: usize,
        status: &'static str,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        finish: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.s3_tabs.get_mut(&tab) else {
            return;
        };
        if state.pending.is_some() {
            return;
        }
        state.error = None;
        state.menu = None;
        state.status = status;
        if status == "common.loading" {
            RefreshRotation::update(&mut state.refresh_rotation, true, cx);
        }
        let task = self.runtime.spawn(work);
        let id = task.id();
        state.pending = Some(task.abort_handle());
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let result = task.await.unwrap_or_else(|_| Err("common.error".into()));
            let _ = view.update_in(cx, |this, w, cx| {
                let Some(state) = this.s3_tabs.get_mut(&tab) else {
                    return;
                };
                if state.pending.as_ref().map(|task| task.id()) != Some(id) {
                    return;
                }
                state.pending = None;
                state.overwrite = None;
                if status == "common.loading" {
                    RefreshRotation::update(&mut state.refresh_rotation, false, cx);
                }
                match result {
                    Ok(value) => finish(this, value, w, cx),
                    Err(error) => state.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_s3(&mut self, tab: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.s3_tabs.get_mut(&tab) else {
            return;
        };
        if state.pending.is_some() || !state.draft.can_connect(state.original.as_ref(), cx) {
            return;
        }
        let profile = state.draft.profile(cx, state.original.as_ref());
        let original = state.original.clone();
        let save = state.draft.favorite;
        let location = Location {
            bucket: profile.s3.as_ref().unwrap().bucket.clone(),
            prefix: String::new(),
        };
        state.show_connection = true;
        self.s3_request(
            tab,
            "s3.connecting",
            async move {
                let secret = match profile.password.clone() {
                    Some(secret) => secret,
                    None => yassh_gpui::secrets::resolve_password(&profile)?
                        .ok_or("s3.missingSecret")?,
                };
                let storage = Storage::new(&profile, secret)?;
                let entries = storage.list(&location).await?;
                Ok((storage, location, entries, profile))
            },
            move |this, (storage, location, entries, profile), w, cx| {
                let saved = if save
                    && (original.as_ref().is_none_or(|old| {
                        old.name != profile.name
                            || old.host != profile.host
                            || old.user != profile.user
                            || old.s3 != profile.s3
                            || old.category_id != profile.category_id
                    }) || profile.password.is_some())
                {
                    this.save_s3_profile(profile.clone(), original.as_ref(), cx)
                } else {
                    original.clone()
                };
                let state = this.s3_tabs.get_mut(&tab).unwrap();
                if save && saved.is_none() {
                    state.error = Some(
                        this.home_state
                            .notice
                            .unwrap_or("gpui.catalogSaveError")
                            .into(),
                    );
                    return;
                }
                this.inactive_forms.remove(&tab);
                state.original = saved;
                state.storage = Some(storage);
                state.location = location;
                state.replace_entries(entries);
                state
                    .draft
                    .secret
                    .update(cx, |field, cx| field.set_value("", w, cx));
            },
            w,
            cx,
        );
    }

    fn browse_s3(
        &mut self,
        tab: usize,
        location: Location,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(storage) = self.s3_tabs.get(&tab).and_then(|s| s.storage.clone()) else {
            return;
        };
        self.s3_request(
            tab,
            "common.loading",
            async move {
                let entries = storage.list(&location).await?;
                Ok((location, entries))
            },
            move |this, (location, entries), _, _| {
                let state = this.s3_tabs.get_mut(&tab).unwrap();
                if state.location != location {
                    state.scroll = UniformListScrollHandle::new();
                    state.location = location;
                }
                state.replace_entries(entries);
            },
            w,
            cx,
        );
    }

    fn open_s3_entry(&mut self, tab: usize, entry: Entry, w: &mut Window, cx: &mut Context<Self>) {
        let location = &self.s3_tabs[&tab].location;
        match entry.kind {
            Kind::Bucket => self.browse_s3(
                tab,
                Location {
                    bucket: entry.key,
                    prefix: String::new(),
                },
                w,
                cx,
            ),
            Kind::Folder => self.browse_s3(
                tab,
                Location {
                    bucket: location.bucket.clone(),
                    prefix: entry.key,
                },
                w,
                cx,
            ),
            Kind::Object => self.pick_s3_download(tab, entry, w, cx),
        }
    }

    fn pick_s3_download(
        &mut self,
        tab: usize,
        entry: Entry,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if s3::validate_download_name(&entry.name).is_err() {
            self.notify_error("common.error", "errors.invalidRemoteFilename", cx);
            return;
        }
        let Some(state) = self.s3_tabs.get(&tab) else {
            return;
        };
        let location = state.location.clone();
        let Some(home) = yassh_gpui::paths::home_dir() else {
            return;
        };
        let picker = cx.prompt_for_new_path(&home, Some(&entry.name));
        cx.spawn_in(w, async move |view, cx| {
            if let Ok(Ok(Some(path))) = picker.await {
                let _ = view.update_in(cx, |this, w, cx| {
                    this.download_s3(tab, location, entry, path, w, cx);
                });
            }
        })
        .detach();
    }

    fn download_s3(
        &mut self,
        tab: usize,
        location: Location,
        entry: Entry,
        path: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .s3_tabs
            .get_mut(&tab)
            .filter(|state| state.accepts_file_drop() && state.location == location)
        else {
            return;
        };
        let Some(storage) = state.storage.clone() else {
            return;
        };
        let transfer = Transfer::new(Direction::Download, [entry.name.clone()]);
        let transfer = transfer.start(&mut state.transfers);
        self.watch_transfer(tab, &transfer, cx);
        self.s3_request(
            tab,
            "sftp.downloading",
            async move {
                let item = &transfer.items[0];
                let result = tokio::select! {
                    biased;
                    _ = wait_for_cancel(&transfer) => Ok(()),
                    result = storage.download_entry(&location, &entry, &path, |bytes, total| {
                        item.update_bytes(bytes, total);
                    }) => result,
                };
                transfer.finish(result.is_err());
                result
            },
            |_, _, _, _| {},
            w,
            cx,
        );
    }

    fn pick_s3_upload(&mut self, tab: usize, w: &mut Window, cx: &mut Context<Self>) {
        let location = self.s3_tabs[&tab].location.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(self.t("sftp.upload").into()),
        });
        cx.spawn_in(w, async move |view, cx| {
            if let Ok(Ok(Some(paths))) = picker.await {
                let _ = view.update_in(cx, |this, w, cx| {
                    if this
                        .s3_tabs
                        .get(&tab)
                        .is_some_and(|s| s.location == location)
                    {
                        this.upload_s3(tab, paths, None, w, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn upload_s3(
        &mut self,
        tab: usize,
        paths: Vec<PathBuf>,
        folder_prefix: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .s3_tabs
            .get_mut(&tab)
            .filter(|state| state.accepts_file_drop())
        else {
            return;
        };
        let Some(storage) = state.storage.clone() else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let location = state.location.clone();
        let mut destination = location.clone();
        if let Some(prefix) = folder_prefix {
            let folder_name = prefix
                .strip_prefix(&location.prefix)
                .and_then(|name| name.strip_suffix('/'));
            if !folder_name.is_some_and(s3::valid_component) {
                return;
            }
            destination.prefix = prefix.to_owned();
        }
        let labels = paths.iter().map(|path| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        });
        let transfer = Transfer::new(Direction::Upload, labels);
        let cancelled = transfer.cancelled.clone();
        let (show_prompt, prompts) = tokio::sync::mpsc::unbounded_channel();
        let listing = (location == destination).then(|| state.listing.entries.clone());
        let transfer = transfer.start(&mut state.transfers);
        self.watch_transfer(tab, &transfer, cx);
        self.s3_request(
            tab,
            "sftp.uploading",
            async move {
                let error = tokio::select! {
                    biased;
                    _ = wait_for_cancel(&transfer) => None,
                    error = upload::run(&storage, &destination, listing, paths, &transfer, show_prompt) => error,
                };
                transfer.finish(error.is_some());
                let entries = storage.list(&location).await;
                Ok((entries, error))
            },
            move |this, (entries, error), _, _| {
                let state = this.s3_tabs.get_mut(&tab).unwrap();
                state.refresh_after_change(entries);
                if let Some(error) = error {
                    state.error = Some(error);
                }
            },
            w,
            cx,
        );
        self.watch_upload_conflicts(tab, prompts, cancelled, w, cx);
    }

    fn s3_folder_dialog(&mut self, tab: usize, w: &mut Window, cx: &mut Context<Self>) {
        let field = input(String::new(), false, w, cx);
        field.update(cx, |field, cx| field.focus(w, cx));
        cx.subscribe(&field, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        self.s3_tabs.get_mut(&tab).unwrap().dialog = Some(Dialog::Folder(field));
        cx.notify();
    }

    fn confirm_s3_dialog(&mut self, tab: usize, w: &mut Window, cx: &mut Context<Self>) {
        let state = self.s3_tabs.get_mut(&tab).unwrap();
        let Some(storage) = state.storage.clone() else {
            return;
        };
        let location = state.location.clone();
        let Some(dialog) = state.dialog.take() else {
            return;
        };
        let (key, create, folder) = match dialog {
            Dialog::Folder(field) => {
                let name = field.read(cx).value();
                if !s3::valid_component(name.trim()) {
                    return;
                }
                (format!("{}{}/", location.prefix, name.trim()), true, true)
            }
            Dialog::Delete(entry) => (entry.key, false, entry.kind == Kind::Folder),
        };
        self.s3_request(
            tab,
            "common.loading",
            async move {
                let result = if create {
                    storage.create_folder(&location.bucket, &key).await
                } else if folder {
                    storage.delete_folder(&location.bucket, &key).await
                } else {
                    storage.delete_object(&location.bucket, &key).await
                };
                Ok((storage.list(&location).await, result))
            },
            move |this, (entries, result), _, _| {
                let state = this.s3_tabs.get_mut(&tab).unwrap();
                state.refresh_after_change(entries);
                if let Err(error) = result {
                    state.error = Some(error);
                }
            },
            w,
            cx,
        );
    }

    pub(super) fn s3_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let Page::Remote(tab) = self.page else {
            return None;
        };
        let state = self.s3_tabs.get(&tab)?;
        if let Some(menu) = state.menu.as_ref() {
            let p = self.ui.palette();
            let hover = p.hover;
            let mut panel = self
                .surface()
                .occlude()
                .min_w(px(190.))
                .rounded(px(9.))
                .p(px(5.))
                .shadow_lg()
                .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                    if let Some(state) = this.s3_tabs.get_mut(&tab) {
                        state.menu = None;
                        cx.notify();
                    }
                }));
            let actions: &[(&str, &str)] = match menu.entry.kind {
                Kind::Bucket => &[("folder-open", "sftp.open")],
                Kind::Folder => &[
                    ("folder-open", "sftp.open"),
                    ("download", "sftp.download"),
                    ("trash-2", "common.delete"),
                ],
                Kind::Object => &[("download", "sftp.download"), ("trash-2", "common.delete")],
            };
            for &(glyph, label) in actions {
                let deleting = label == "common.delete";
                let entry = menu.entry.clone();
                panel = panel.child(
                    row()
                        .id(label)
                        .px(px(12.))
                        .py(px(9.))
                        .gap(px(10.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(move |d| d.bg(rgb(hover)))
                        .when(deleting, |d| d.text_color(rgb(0xef4444)))
                        .child(icon(glyph, 16.))
                        .child(self.t(label))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            let Some(state) = this.s3_tabs.get_mut(&tab) else {
                                return;
                            };
                            state.menu = None;
                            if deleting {
                                state.dialog = Some(Dialog::Delete(entry.clone()));
                            } else if label == "sftp.download" {
                                this.pick_s3_download(tab, entry.clone(), w, cx);
                            } else {
                                this.open_s3_entry(tab, entry.clone(), w, cx);
                            }
                            cx.notify();
                        })),
                );
            }
            return Some(
                anchored()
                    .position(menu.position)
                    .offset(point(px(2.), px(2.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(panel)
                    .into_any_element(),
            );
        }
        let dialog = state.dialog.as_ref()?;
        let p = self.ui.palette();
        let deleting = matches!(dialog, Dialog::Delete(_));
        let (content, valid) = match dialog {
            Dialog::Folder(field) => (
                column()
                    .gap(px(8.))
                    .child(self.t("sftp.folderName"))
                    .child(self.text_input(field, 10.)),
                s3::valid_component(field.read(cx).value().trim()),
            ),
            Dialog::Delete(entry) => (
                column().gap(px(8.)).child(
                    self.t(if entry.kind == Kind::Folder {
                        "sftp.deleteFolderConfirm"
                    } else {
                        "sftp.deleteConfirm"
                    })
                    .replace("{name}", &entry.name),
                ),
                true,
            ),
        };
        let cancel = self
            .button("s3-cancel", self.t("common.cancel"), false)
            .flex_1()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.s3_tabs.get_mut(&tab).unwrap().dialog = None;
                cx.notify();
            }));
        let confirm = if deleting {
            Self::button_with_colors(
                "s3-delete-confirm",
                self.t("common.delete"),
                rgb(0xef4444),
                rgb(0xffffff),
                rgb(0xdc2626).into(),
            )
        } else {
            self.button("s3-folder-confirm", self.t("common.save"), true)
        };
        let panel = self
            .surface()
            .w(px(400.))
            .rounded(px(12.))
            .p(px(24.))
            .shadow_lg()
            .bg(rgb(p.background))
            .child(
                column()
                    .gap(px(16.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(self.font() * 1.2))
                            .child(self.t(if deleting {
                                "common.delete"
                            } else {
                                "sftp.newFolder"
                            })),
                    )
                    .child(content)
                    .child(
                        row().gap(px(10.)).child(cancel).child(
                            confirm
                                .flex_1()
                                .when(!valid, |d| d.opacity(0.5).cursor_default())
                                .when(valid, |d| {
                                    d.on_click(cx.listener(move |this, _, w, cx| {
                                        this.confirm_s3_dialog(tab, w, cx)
                                    }))
                                }),
                        ),
                    ),
            );
        Some(
            center()
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .bg(rgba(0x00000066))
                .occlude()
                .child(panel)
                .into_any_element(),
        )
    }
}

impl S3Tab {
    fn refresh_after_change(&mut self, entries: Result<Vec<Entry>, String>) {
        match entries {
            Ok(entries) => self.replace_entries(entries),
            Err(error) => {
                self.selected = None;
                self.error = Some(error);
            }
        }
    }

    fn replace_entries(&mut self, entries: Vec<Entry>) {
        self.listing = Rc::new(Listing {
            entries: Arc::new(entries),
            modified: RefCell::default(),
        });
        self.selected = None;
    }

    pub(super) fn accepts_file_drop(&self) -> bool {
        self.storage.is_some()
            && self.pending.is_none()
            && self.dialog.is_none()
            && self.menu.is_none()
            && !self.location.bucket.is_empty()
    }

    pub(super) fn saved_profile(&self) -> Option<&SshConfig> {
        self.original.as_ref().filter(|profile| profile.id.is_some())
    }

    pub(super) fn can_switch_protocol(&self) -> bool {
        self.original.is_none()
            && self.storage.is_none()
            && self.pending.is_none()
            && !self.show_connection
    }

    pub(super) fn mask_secret(&self, w: &mut Window, cx: &mut App) {
        self.draft
            .secret
            .update(cx, |field, cx| field.set_masked(true, w, cx));
    }

    pub fn title(&self, c: &Client, cx: &App) -> String {
        let name = self.draft.name.read(cx).value();
        if name.trim().is_empty() {
            if self.storage.is_some() || self.original.is_some() {
                let bucket = self.draft.bucket.read(cx).value();
                let endpoint = self.draft.endpoint.read(cx).value();
                format!(
                    "S3 · {}",
                    if bucket.trim().is_empty() {
                        endpoint.trim()
                    } else {
                        bucket.trim()
                    }
                )
            } else {
                c.t("s3.add")
            }
        } else {
            format!("S3 · {}", name.trim())
        }
    }

    pub fn view(&self, tab: usize, c: &Client, w: &Window, cx: &Context<Client>) -> Div {
        if self.storage.is_some() {
            div()
                .flex()
                .items_stretch()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.browser(tab, c, cx))
                .child(c.transfer_panel(tab, &self.transfers, cx))
        } else if self.show_connection {
            self.connection_view(tab, c, cx)
        } else {
            self.form(tab, c, w, cx)
        }
    }

    fn connection_view(&self, tab: usize, c: &Client, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let name = self.draft.name.read(cx).value();
        let endpoint = self.draft.endpoint.read(cx).value();
        let failed = self.error.is_some();
        let status_color = if failed { 0xef4444 } else { p.accent };
        let mut actions = row().flex_wrap().gap(px(12.)).child(
            c.button("s3-connection-close", c.t("common.close"), false)
                .h_auto()
                .px(px(32.))
                .py(px(12.))
                .on_click(cx.listener(move |this, _, _, cx| this.close_remote(tab, cx))),
        );
        if failed {
            actions = actions
                .child(
                    c.button("s3-connection-edit", c.t("common.edit"), false)
                        .h_auto()
                        .py(px(12.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let state = this.s3_tabs.get_mut(&tab).unwrap();
                            state.show_connection = false;
                            state.error = None;
                            cx.notify();
                        })),
                )
                .child(
                    c.button("s3-connection-retry", c.t("terminal.reconnect"), true)
                        .h_auto()
                        .py(px(12.))
                        .on_click(cx.listener(move |this, _, w, cx| this.connect_s3(tab, w, cx))),
                );
        }

        center().flex_1().min_w_0().min_h_0().child(
            column()
                .id(("s3-connection", tab))
                .w(px(550.))
                .max_w(relative(0.95))
                .max_h(relative(0.96))
                .overflow_y_scrollbar()
                .p(px(48.))
                .gap(px(50.))
                .child(
                    row()
                        .gap(px(16.))
                        .child(
                            center()
                                .size(px(48.))
                                .flex_shrink_0()
                                .rounded(px(12.))
                                .bg(rgb(p.accent))
                                .text_color(rgb(0xffffff))
                                .child(icon("box", 26.)),
                        )
                        .child(
                            column()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(c.font() + 6.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(if name.trim().is_empty() {
                                            c.t("s3.title")
                                        } else {
                                            name.trim().to_owned()
                                        }),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(c.small_font(1.)))
                                        .text_color(rgb(p.muted))
                                        .child(format!("S3 {}", endpoint.trim())),
                                ),
                        ),
                )
                .child(connection_diagram(c, "box", !failed, false))
                .child(
                    center()
                        .gap(px(12.))
                        .text_color(rgb(status_color))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(c.font() + 2.))
                        .when(!failed, |d| {
                            d.child(connection_spinner(
                                "s3-connection-status",
                                20.,
                                status_color,
                                1000,
                            ))
                        })
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .child(c.t(self.error.as_deref().unwrap_or(self.status))),
                        ),
                )
                .child(actions),
        )
    }

    fn form(&self, tab: usize, c: &Client, w: &Window, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let draft = &self.draft;
        let busy = self.pending.is_some();
        let can_save = !busy && draft.can_save(cx);
        let can_connect = !busy && draft.can_connect(self.original.as_ref(), cx);
        let heading = |key| {
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(c.small_font(2.)))
                .text_color(rgb(p.muted))
                .mb(px(10.))
                .child(c.t(key).to_uppercase())
        };
        let field = |key, state: &Entity<InputState>| {
            column()
                .flex_1()
                .min_w_0()
                .gap(px(5.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(c.t(key)))
                .child(c.text_input(state, 8.).disabled(busy))
        };
        let line = || {
            row()
                .w_full()
                .min_w_0()
                .gap(px(12.))
                .py(px(8.))
                .border_b_1()
                .border_color(rgba(p.border))
        };
        let mut general = column()
            .child(heading("connection.general"))
            .child(line().child(field("connection.name", &draft.name)));
        if !c.config.server_categories.is_empty() {
            let mut options = vec![(String::new(), c.t("home.uncategorized"))];
            options.extend(
                c.config
                    .server_categories
                    .iter()
                    .map(|category| (category.id.clone(), category.name.clone())),
            );
            general = general.child(line().justify_between().child(c.t("home.category")).child(
                c.select(
                    &format!("s3-category-{tab}"),
                    280.,
                    &draft.category,
                    options,
                    cx,
                    move |this, value, _, cx| {
                        if let Some(state) = this.s3_tabs.get_mut(&tab)
                            && state.pending.is_none()
                        {
                            state.draft.category = value;
                            cx.notify();
                        }
                    },
                ),
            ));
        }
        let (secret, masked) = (
            &draft.secret,
            draft.secret.read(cx).presentation().is_masked(),
        );
        general = general
            .child(line().child(field("s3.endpoint", &draft.endpoint)))
            .child(
                line()
                    .child(field("s3.region", &draft.region))
                    .child(field("s3.bucket", &draft.bucket)),
            )
            .child(
                line()
                    .justify_between()
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(c.t("s3.pathStyle")),
                            )
                            .child(
                                div()
                                    .text_size(px(c.small_font(1.)))
                                    .text_color(rgb(p.muted))
                                    .child(c.t("s3.pathStyleHint")),
                            ),
                    )
                    .child(
                        c.switch(draft.path_style)
                            .id("s3-path-style")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let state = this.s3_tabs.get_mut(&tab).unwrap();
                                if state.pending.is_none() {
                                    state.draft.path_style = !state.draft.path_style;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(heading("connection.auth").mt(px(20.)))
            .child(line().child(field("s3.access", &draft.access)))
            .child(
                column()
                    .gap(px(5.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(rgba(p.border))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(c.t("s3.secret")),
                    )
                    .child(
                        row()
                            .relative()
                            .child(c.text_input(secret, 8.).disabled(busy).pr(px(40.)))
                            .child(
                                c.icon_button(
                                    "s3-secret-toggle",
                                    if masked { "eye" } else { "eye-off" },
                                    18.,
                                    c.t(if masked { "connection.showSecret" } else { "connection.hideSecret" }),
                                )
                                .absolute()
                                .right(px(5.))
                                .opacity(0.55)
                                .hover(|d| d.opacity(1.))
                                .on_click(cx.listener(
                                    move |this, _, w, cx| {
                                        this.s3_tabs[&tab].draft.secret.update(cx, |field, cx| {
                                            field.set_masked(!masked, w, cx)
                                        });
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
            .when(self.original.is_none(), |general| {
                general.child(
                    row()
                        .w_full()
                        .min_w_0()
                        .gap(px(16.))
                        .py(px(8.))
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(c.t("connection.saveToFavorites")),
                                )
                                .child(
                                    div()
                                        .text_size(px(c.small_font(1.)))
                                        .text_color(rgb(p.muted))
                                        .child(c.t("gpui.favoriteCredentials")),
                                ),
                        )
                        .child(
                            c.switch(draft.favorite)
                                .id("s3-favorite")
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let state = this.s3_tabs.get_mut(&tab).unwrap();
                                    if state.pending.is_none() {
                                        state.draft.favorite = !state.draft.favorite;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            });

        let form = column()
            .w_full()
            .max_w(px(620.))
            .mx_auto()
            .p(px(
                (f32::from(w.viewport_size().width) * 0.03).clamp(16., 36.)
            ))
            .child(c.connection_header(tab, self.can_switch_protocol(), cx))
            .child(c.surface().rounded(px(12.)).p(px(15.)).child(general))
            .when_some(self.error.as_ref(), |d, error| {
                d.child(
                    div()
                        .mt(px(10.))
                        .text_color(rgb(0xef4444))
                        .child(c.t(error)),
                )
            })
            .child(
                row()
                    .mt(px(25.))
                    .gap(px(15.))
                    .child(
                        c.button("s3-save", icon("save", 20.), false)
                            .role(Role::Button)
                            .flex_1()
                            .h(px(28. + c.font() * 1.5))
                            .child(c.t("common.save"))
                            .when(!can_save, |d| d.opacity(0.5).cursor_default())
                            .when(can_save, |d| {
                                d.focusable()
                                    .tab_stop(true)
                                    .focus_visible(|d| d.border_2().border_color(rgb(p.text)))
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.save_s3(tab, cx)),
                                    )
                            }),
                    )
                    .child(
                        c.button(
                            "s3-connect",
                            icon(if busy { "loader-circle" } else { "play" }, 20.),
                            true,
                        )
                        .flex_1()
                        .h(px(28. + c.font() * 1.5))
                        .child(c.t(if busy {
                            self.status
                        } else {
                            "connection.connect"
                        }))
                        .when(!can_connect, |d| d.opacity(0.5).cursor_default())
                        .role(Role::Button)
                        .when(can_connect, |d| {
                            d.focusable()
                                .tab_stop(true)
                                .focus_visible(|d| d.border_2().border_color(rgb(0xffffff)))
                                .on_click(
                                    cx.listener(move |this, _, w, cx| this.connect_s3(tab, w, cx)),
                                )
                        }),
                    ),
            );
        div().flex_1().min_w_0().min_h_0().child(
            div()
                .size_full()
                .overflow_y_scrollbar()
                .id(("connection", tab))
                .child(form),
        )
    }

    fn browser(&self, tab: usize, c: &Client, cx: &Context<Client>) -> Div {
        let p = c.ui.palette();
        let (hover, muted, border) = (p.hover, p.muted, p.border);
        let busy = self.pending.is_some();
        let editable = !busy && self.dialog.is_none() && self.menu.is_none();
        let in_bucket = !self.location.bucket.is_empty();
        let entry = self
            .selected
            .and_then(|index| self.listing.entries.get(index))
            .filter(|entry| entry.kind != Kind::Bucket);
        let location = self.location.clone();
        let fixed_bucket = !self.draft.bucket.read(cx).value().trim().is_empty();
        let parent = if !location.prefix.is_empty() {
            let parent = location
                .prefix
                .strip_suffix('/')
                .unwrap_or(&location.prefix)
                .rsplit_once('/')
                .map_or(String::new(), |(parent, _)| format!("{parent}/"));
            Some(Location {
                bucket: location.bucket.clone(),
                prefix: parent,
            })
        } else if in_bucket && !fixed_bucket {
            Some(Location::default())
        } else {
            None
        };
        let toolbar = row()
            .h(px(54.))
            .gap(px(8.))
            .px(px(12.))
            .border_b_1()
            .border_color(rgba(border))
            .child(
                c.icon_button("s3-back", "arrow-up", 18., c.t("sftp.parentDir"))
                    .when(!editable || parent.is_none(), |d| {
                        d.opacity(0.4).cursor_default()
                    })
                    .when_some(parent.filter(|_| editable), |d, parent| {
                        d.on_click(cx.listener(move |this, _, w, cx| {
                            this.browse_s3(tab, parent.clone(), w, cx)
                        }))
                    }),
            )
            .child(
                center()
                    .id("s3-refresh")
                    .role(Role::Button)
                    .aria_label(c.t("sftp.refresh"))
                    .tooltip({
                        let label = c.t("sftp.refresh");
                        move |window, cx| gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                    })
                    .when(editable, |d| d.focusable().tab_stop(true)
                        .focus_visible(|d| d.border_2().border_color(rgb(p.text))))
                    .rounded(px(6.))
                    .size(px(28.))
                    .cursor_pointer()
                    .child(RefreshIcon(self.refresh_rotation))
                    .when(!editable, |d| d.opacity(0.4).cursor_default())
                    .when(editable, |d| {
                        d.on_click(cx.listener(move |this, _, w, cx| {
                            let location = this.s3_tabs[&tab].location.clone();
                            this.browse_s3(tab, location, w, cx);
                        }))
                    }),
            )
            .child(icon("box", 18.).text_color(rgb(p.accent)))
            .child(
                row().flex_1().min_w_0().gap(px(5.)).child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(muted))
                        .child(self.draft.endpoint.read(cx).value()),
                ),
            );
        let breadcrumb = |title: String, destination: Location, id: usize| {
            div()
                .id(("s3-crumb", id))
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .rounded(px(5.))
                .px(px(5.))
                .py(px(3.))
                .hover(move |d| d.bg(rgb(hover)))
                .child(title)
                .when(editable, |d| {
                    d.on_click(cx.listener(move |this, _, w, cx| {
                        this.browse_s3(tab, destination.clone(), w, cx)
                    }))
                })
        };
        let mut path = row()
            .gap(px(3.))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px(px(12.))
            .py(px(9.))
            .border_b_1()
            .border_color(rgba(border));
        if !fixed_bucket {
            path = path.child(breadcrumb(c.t("s3.buckets"), Location::default(), 0));
        }
        if in_bucket {
            path = path
                .when(!fixed_bucket, |d| {
                    d.child(icon("chevron-right", 13.).text_color(rgb(muted)))
                })
                .child(breadcrumb(
                    location.bucket.clone(),
                    Location {
                        bucket: location.bucket.clone(),
                        prefix: String::new(),
                    },
                    1,
                ));
            let mut prefix = String::new();
            for (i, segment) in location
                .prefix
                .strip_suffix('/')
                .unwrap_or(&location.prefix)
                .split('/')
                .filter(|_| !location.prefix.is_empty())
                .enumerate()
            {
                prefix.push_str(segment);
                prefix.push('/');
                path = path
                    .child(icon("chevron-right", 13.).text_color(rgb(muted)))
                    .child(breadcrumb(
                        segment.into(),
                        Location {
                            bucket: location.bucket.clone(),
                            prefix: prefix.clone(),
                        },
                        i + 2,
                    ));
            }
        }
        let actions = [
            ("s3-new-folder", "folder-plus", "sftp.newFolder", in_bucket),
            ("s3-upload", "upload", "sftp.upload", in_bucket),
            ("s3-download", "download", "sftp.download", entry.is_some()),
            ("s3-delete", "trash-2", "common.delete", entry.is_some()),
        ];
        let entry = entry.cloned();
        let listing = Rc::downgrade(&self.listing);
        let selected = self.selected;
        let client = cx.weak_entity();
        let run = move |id: &'static str, w: &mut Window, cx: &mut App| {
            let _ = client.update(cx, |this, cx| {
                if this.page != Page::Remote(tab) {
                    return;
                }
                let Some(state) = this.s3_tabs.get_mut(&tab) else {
                    return;
                };
                if state.pending.is_some()
                    || state.dialog.is_some()
                    || state.menu.is_some()
                    || state.selected != selected
                    || !listing.ptr_eq(&Rc::downgrade(&state.listing))
                {
                    return;
                }
                match (id, &entry) {
                    ("s3-new-folder", _) => this.s3_folder_dialog(tab, w, cx),
                    ("s3-upload", _) => this.pick_s3_upload(tab, w, cx),
                    ("s3-download", Some(entry)) => {
                        this.pick_s3_download(tab, entry.clone(), w, cx)
                    }
                    ("s3-delete", Some(entry)) => {
                        state.dialog = Some(Dialog::Delete(entry.clone()));
                        cx.notify();
                    }
                    _ => {}
                }
            });
        };
        let buttons = actions.map(|(id, glyph, key, enabled)| {
            let run = run.clone();
            c.button(id, icon(glyph, 16.), false)
                .role(Role::Button)
                .h(px(32.))
                .child(c.t(key))
                .when(id == "s3-delete", |d| d.text_color(rgb(0xef4444)))
                .when(!editable || !enabled, |d| d.opacity(0.45).cursor_default())
                .when(editable && enabled, |d| {
                    d.focusable()
                        .tab_stop(true)
                        .focus_visible(|d| d.border_1().border_color(rgb(p.text)))
                        .on_click(move |_, w, cx| run(id, w, cx))
                })
        });
        let labels = actions.map(|(_, _, key, _)| c.t(key));
        let menu = gpui_component::button::Button::new("s3-more")
            .icon(icon("ellipsis", 18.))
            .accessibility_label(c.t("s3.actions"))
            .tooltip(c.t("s3.actions"))
            .tab_stop(true)
            .size(px(32.));
        let upload = c
            .icon_button("s3-upload-compact", "upload", 18., c.t("sftp.upload"))
            .when(!editable || !in_bucket, |d| {
                d.opacity(0.45).cursor_default()
            })
            .when(editable && in_bucket, |d| {
                let run = run.clone();
                d.on_click(move |_, w, cx| run("s3-upload", w, cx))
            });
        let threshold = px(440. + 25. * c.font());
        let toolbar = container_query(move |size, _, _| {
            use gpui_component::menu::{DropdownMenu, PopupMenuItem};
            if size.width >= threshold {
                toolbar.children(buttons)
            } else {
                toolbar.child(upload).child(menu.dropdown_menu_with_anchor(
                    Anchor::TopRight,
                    move |mut menu, _, _| {
                        for ((id, glyph, _, enabled), label) in actions.iter().copied().zip(&labels)
                        {
                            if id == "s3-upload" {
                                continue;
                            }
                            let run = run.clone();
                            menu = menu.item(
                                PopupMenuItem::new(label.clone())
                                    .icon(icon(glyph, 16.))
                                    .disabled(!editable || !enabled)
                                    .on_click(move |_, w, cx| run(id, w, cx)),
                            );
                        }
                        menu
                    },
                ))
            }
        })
        .h(px(54.))
        .flex_none();
        let cell = |width: f32| {
            div()
                .min_w_0()
                .truncate()
                .px(px(9.))
                .when(width == 0., |d| d.flex_1())
                .when(width > 0., |d| {
                    d.w(px(width)).max_w(relative(0.23)).flex_shrink_0()
                })
        };
        let header = row()
            .h(px(41.))
            .flex_none()
            .font_weight(FontWeight::BOLD)
            .border_b_1()
            .border_color(rgba(border))
            .mr(Scrollbar::width())
            .child(div().w(px(39.)))
            .child(cell(0.).child(c.t("sftp.name")))
            .child(cell(100.).child(c.t("sftp.type")))
            .child(cell(100.).child(c.t("sftp.size")))
            .child(cell(160.).child(c.t("sftp.modified")));
        let listing = self.listing.clone();
        let selected = self.selected;
        let labels = [c.t("s3.bucketType"), c.t("sftp.folder"), c.t("sftp.file")];
        let count = listing.entries.len();
        let drop_highlight = p.accent;
        let can_drop = self.accepts_file_drop();
        #[cfg(windows)]
        let drag_location = self.location.clone();
        let renderer = cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
            range
                .map(|index| {
                    let entry = &listing.entries[index];
                    let (glyph, color, label) = match entry.kind {
                        Kind::Bucket => ("box", 0xf59e0b, &labels[0]),
                        Kind::Folder => ("folder", 0xf59e0b, &labels[1]),
                        Kind::Object => ("file", muted, &labels[2]),
                    };
                    let modified = listing.modified(index);
                    let size = if entry.kind == Kind::Object {
                        super::remote::s3_size_label(entry.size)
                    } else {
                        "--".into()
                    };
                    let row = row().id(("s3-entry", index));
                    #[cfg(windows)]
                    let row = row.when(editable && can_drop && entry.kind != Kind::Bucket, |d| {
                        let owner = cx.entity().downgrade();
                        let location = drag_location.clone();
                        d.on_drag(entry.clone(), move |entry, _, w, cx| {
                            if let Some(client) = owner.upgrade()
                                && let Some(state) = client.read(cx).s3_tabs.get(&tab)
                                && state.accepts_file_drop()
                                && state.location == location
                                && let Some(storage) = state.storage.clone()
                            {
                                let files = crate::drag_out::RemoteFiles::S3 {
                                    storage,
                                    location: location.clone(),
                                    entry: entry.clone(),
                                };
                                crate::drag_out::start(tab, files, owner.clone(), w, cx);
                            }
                            cx.new(|_| EmptyView)
                        })
                    });
                    row
                        .w_full()
                        .h(px(40.))
                        .flex_none()
                        .border_b_1()
                        .border_color(rgba(border))
                        .when(selected == Some(index), |d| d.bg(rgb(hover)))
                        .hover(move |d| d.bg(rgb(hover)))
                        .cursor_pointer()
                        .child(
                            center()
                                .w(px(39.))
                                .child(icon(glyph, 18.).text_color(rgb(color))),
                        )
                        .child(cell(0.).child(entry.name.clone()))
                        .child(cell(100.).text_color(rgb(muted)).child(label.clone()))
                        .child(cell(100.).text_color(rgb(muted)).child(size))
                        .child(cell(160.).text_color(rgb(muted)).child(modified))
                        .when(
                            can_drop
                                && entry.kind == Kind::Folder
                                && s3::valid_component(&entry.name),
                            |d| {
                                let prefix = entry.key.clone();
                                d.drag_over::<ExternalPaths>(move |d, _, _, _| {
                                    folder_drop_style(d, drop_highlight)
                                })
                                .on_drop(cx.listener(
                                    move |this, paths: &ExternalPaths, w, cx| {
                                        if this.page == Page::Remote(tab) {
                                            this.upload_s3(
                                                tab,
                                                paths.paths().to_vec(),
                                                Some(&prefix),
                                                w,
                                                cx,
                                            );
                                        }
                                    },
                                ))
                            },
                        )
                        .when(editable, |d| {
                            let context_listing = listing.clone();
                            let listing = listing.clone();
                            d.on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    let Some(state) = this
                                        .s3_tabs
                                        .get_mut(&tab)
                                        .filter(|s| Rc::ptr_eq(&s.listing, &context_listing))
                                    else {
                                        return;
                                    };
                                    state.selected = Some(index);
                                    state.menu = Some(EntryMenu {
                                        position: event.position,
                                        entry: context_listing.entries[index].clone(),
                                    });
                                    cx.notify();
                                }),
                            )
                            .on_click(cx.listener(
                                move |this, event: &ClickEvent, w, cx| {
                                    let Some(state) = this
                                        .s3_tabs
                                        .get_mut(&tab)
                                        .filter(|s| Rc::ptr_eq(&s.listing, &listing))
                                    else {
                                        return;
                                    };
                                    let open =
                                        event.click_count() == 2 && state.selected == Some(index);
                                    state.selected = Some(index);
                                    cx.notify();
                                    if open {
                                        this.open_s3_entry(
                                            tab,
                                            listing.entries[index].clone(),
                                            w,
                                            cx,
                                        );
                                    }
                                },
                            ))
                        })
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        });
        column()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(toolbar)
            .child(path)
            .child(header)
            .when_some(self.error.as_ref(), |d, error| {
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
                    .pr(Scrollbar::width())
                    .when(count == 0, |d| {
                        d.child(
                            center()
                                .py(px(24.))
                                .text_color(rgb(muted))
                                .child(c.t(if busy {
                                    self.status
                                } else if in_bucket {
                                    "sftp.empty"
                                } else {
                                    "s3.noBuckets"
                                })),
                        )
                    })
                    .when(count > 0, |d| {
                        d.child(
                            uniform_list(("s3-rows", tab), count, renderer)
                                .track_scroll(&self.scroll)
                                .id(("s3-rows", tab))
                                .lock_scroll_axis()
                                .w_full()
                                .min_h_0()
                                .flex_1(),
                        )
                        .child(Scrollbar::vertical(&self.scroll))
                    }),
            )
            .child(
                row()
                    .h(px(32.))
                    .px(px(12.))
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(rgba(border))
                    .text_color(rgb(muted))
                    .when(busy, |d| {
                        d.child(icon("loader-circle", 16.)).child(c.t(self.status))
                    })
                    .when(!busy, |d| {
                        d.child(c.t("s3.items").replace("{count}", &count.to_string()))
                    }),
            )
    }
}
