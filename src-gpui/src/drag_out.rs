//! Windows Explorer drag-out for remote files. The shell reads virtual file
//! streams through OLE after the drop, so no local staging files are needed.
use super::*;
use crate::remote::browser::{Transfer, TransferItem};
use futures::TryStreamExt;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use russh_sftp::client::SftpSession;
use std::{
    collections::HashMap,
    io::{self, Read},
    sync::{Arc, OnceLock, atomic::Ordering},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    runtime::Handle,
};
use tokio_util::io::StreamReader;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use yassh_dragout::{Ended, Item, Outcome, Source};
use yassh_gpui::{
    s3::{self, Entry, Kind, Location, Storage},
    sftp::{subsystem, transfer::Direction, utils},
    ssh::session::Connection,
};

pub(super) enum RemoteFiles {
    Sftp {
        connection: Connection,
        directory: String,
        names: Vec<String>,
    },
    S3 {
        storage: Storage,
        location: Location,
        entry: Entry,
    },
}

pub(super) fn start(
    tab: usize,
    files: RemoteFiles,
    owner: WeakEntity<Client>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(client) = owner.upgrade() else {
        return;
    };
    let client = client.read(cx);
    if client.page != Page::Remote(tab) {
        return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get();
    let window = Window::window_handle(window);
    let names = match &files {
        RemoteFiles::Sftp { names, .. } => names.clone(),
        RemoteFiles::S3 { entry, .. } => vec![entry.name.clone()],
    };
    let transfer = Transfer::new(Direction::Download, names);
    let source = Arc::new(DragSource {
        runtime: client.runtime.clone(),
        files,
        transfer: transfer.clone(),
        plan: OnceLock::new(),
    });

    // OLE pumps the window's message loop. Start it after GPUI has returned from
    // mouse dispatch and released its App/Window borrows.
    cx.spawn(async move |cx| {
        if window.update(cx, |_, w, cx| cx.stop_active_drag(w)).ok() != Some(true)
            || unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) } >= 0
        {
            return;
        }
        let outcome = yassh_dragout::drag(hwnd, source.clone());
        let failed = match outcome {
            Ok(Outcome::Dropped) => false,
            Ok(Outcome::Cancelled) => {
                if !matches!(source.plan.get(), Some(Err(_))) {
                    return;
                }
                true
            }
            Err(error) => {
                yassh_gpui::logger::warn("DragOut", &error.to_string());
                true
            }
        };
        if failed {
            transfer.finish(true);
        }
        let _ = owner.update(cx, |client, cx| {
            let Some(transfers) = client.transfers_mut(tab) else {
                return;
            };
            transfers.push(transfer.clone());
            client.watch_transfer(tab, &transfer, cx);
            cx.notify();
        });
    })
    .detach();
}

struct DragSource {
    runtime: Handle,
    files: RemoteFiles,
    transfer: Transfer,
    plan: OnceLock<Result<Plan, String>>,
}

#[derive(Default)]
struct Plan {
    files: Vec<PlannedFile>,
    paths: HashMap<String, usize>,
    sftp: Option<Arc<SftpSession>>,
}

struct PlannedFile {
    item: Item,
    root: usize,
    key: String,
}

impl Plan {
    fn push(&mut self, root: usize, item: Item, key: String) -> Result<(), String> {
        if item.path.encode_utf16().count() > yassh_dragout::MAX_PATH_LEN {
            return Err("errors.invalidRemoteFilename".into());
        }
        let canonical = item.path.to_uppercase();
        if let Some(&index) = self.paths.get(&canonical) {
            let previous = &self.files[index].item;
            if previous.folder && item.folder && previous.path == item.path {
                return Ok(());
            }
            return Err("errors.invalidRemoteFilename".into());
        }
        self.paths.insert(canonical, self.files.len());
        self.files.push(PlannedFile { item, root, key });
        Ok(())
    }

    fn folder(&mut self, root: usize, path: String, modified: Option<u64>) -> Result<(), String> {
        self.push(
            root,
            Item {
                path,
                folder: true,
                size: 0,
                modified,
            },
            String::new(),
        )
    }

    fn file(
        &mut self,
        root: usize,
        path: String,
        key: String,
        size: u64,
        modified: Option<u64>,
    ) -> Result<(), String> {
        self.push(
            root,
            Item {
                path,
                folder: false,
                size,
                modified,
            },
            key,
        )
    }
}

impl DragSource {
    async fn plan(&self) -> Result<Plan, String> {
        let mut plan = Plan::default();
        match &self.files {
            RemoteFiles::Sftp {
                connection,
                directory,
                names,
            } => {
                let sftp = Arc::new(
                    subsystem::open_subsystem(connection)
                        .await
                        .map_err(|error| error.to_string())?,
                );
                let mut pending = Vec::new();
                for (root, name) in names.iter().enumerate().rev() {
                    let name = s3::validate_download_name(name)?;
                    let key = utils::normalize_remote_path(&format!("{directory}/{name}"));
                    let metadata = sftp
                        .metadata(key.clone())
                        .await
                        .map_err(|error| error.to_string())?;
                    pending.push((root, name.to_owned(), key, metadata));
                }
                while let Some((root, path, key, metadata)) = pending.pop() {
                    let modified = metadata.mtime.map(u64::from);
                    if utils::is_dir(&metadata) {
                        plan.folder(root, path.clone(), modified)?;
                        for child in sftp
                            .read_dir(key.clone())
                            .await
                            .map_err(|error| error.to_string())?
                        {
                            let name = utils::remote_utf8(child.file_name())?;
                            if matches!(name.as_str(), "." | "..") {
                                continue;
                            }
                            let name = s3::validate_download_name(&name)?;
                            let metadata = child.metadata();
                            if !utils::is_symlink(&metadata) {
                                pending.push((
                                    root,
                                    format!("{path}\\{name}"),
                                    format!("{key}/{name}"),
                                    metadata,
                                ));
                            }
                        }
                    } else if metadata.permissions.is_none() || metadata.file_type().is_file() {
                        plan.file(root, path, key, metadata.size.unwrap_or_default(), modified)?;
                    } else {
                        return Err("errors.invalidRemoteFilename".into());
                    }
                }
                plan.sftp = Some(sftp);
            }
            RemoteFiles::S3 {
                storage,
                location,
                entry,
            } => {
                let name = s3::validate_download_name(&entry.name)?;
                if entry.kind == Kind::Object {
                    plan.file(
                        0,
                        name.to_owned(),
                        entry.key.clone(),
                        entry.size,
                        s3_mtime(entry),
                    )?;
                } else {
                    plan.folder(0, name.to_owned(), None)?;
                    for object in storage.list_download_folder(location, entry).await? {
                        let (relative, directory) = s3::download_relative(entry, &object)?;
                        if relative.is_empty() {
                            continue;
                        }
                        let mut path = name.to_owned();
                        let mut parts = relative
                            .strip_suffix('/')
                            .unwrap_or(relative)
                            .split('/')
                            .peekable();
                        while let Some(part) = parts.next() {
                            path.push('\\');
                            path.push_str(s3::validate_download_name(part)?);
                            if directory || parts.peek().is_some() {
                                plan.folder(0, path.clone(), None)?;
                            }
                        }
                        if !directory {
                            let modified = s3_mtime(&object);
                            plan.file(0, path, object.key, object.size, modified)?;
                        }
                    }
                }
            }
        }
        Ok(plan)
    }
}

fn s3_mtime(entry: &Entry) -> Option<u64> {
    let date = chrono::DateTime::parse_from_rfc3339(&entry.modified).ok()?;
    u64::try_from(date.timestamp()).ok()
}

impl Source for DragSource {
    fn items(&self) -> Result<Vec<Item>, String> {
        let plan = self.plan.get_or_init(|| self.runtime.block_on(self.plan()));
        let plan = plan.as_ref().map_err(|error| {
            yassh_gpui::logger::warn("DragOut", error);
            error.clone()
        })?;
        let mut totals: Vec<u64> = vec![0; self.transfer.items.len()];
        for file in &plan.files {
            totals[file.root] = totals[file.root].saturating_add(file.item.size);
        }
        for (item, total) in self.transfer.items.iter().zip(totals) {
            item.set_total(total);
        }
        Ok(plan.files.iter().map(|file| file.item.clone()).collect())
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read + Send>> {
        let plan = self
            .plan
            .get()
            .and_then(|plan| plan.as_ref().ok())
            .ok_or(io::ErrorKind::NotFound)?;
        let file = plan
            .files
            .get(index)
            .filter(|file| !file.item.folder)
            .ok_or(io::ErrorKind::NotFound)?;
        check_cancelled(&self.transfer)?;
        let reader: Box<dyn AsyncRead + Unpin + Send> = self.runtime.block_on(async {
            let reader: Box<dyn AsyncRead + Unpin + Send> = match &self.files {
                RemoteFiles::Sftp { .. } => {
                    let sftp = plan.sftp.as_ref().ok_or(io::ErrorKind::NotConnected)?;
                    Box::new(
                        sftp.open(file.key.clone())
                            .await
                            .map_err(io::Error::other)?,
                    )
                }
                RemoteFiles::S3 {
                    storage, location, ..
                } => {
                    let response = storage
                        .open_download(&location.bucket, &file.key)
                        .await
                        .map_err(io::Error::other)?;
                    Box::new(StreamReader::new(
                        response.bytes_stream().map_err(io::Error::other),
                    ))
                }
            };
            Ok::<_, io::Error>(reader)
        })?;
        Ok(Box::new(DragReader {
            reader,
            source_runtime: self.runtime.clone(),
            transfer: self.transfer.clone(),
            item: self.transfer.items[file.root].clone(),
            remaining: file.item.size,
        }))
    }

    fn started(&self) {}

    fn finished(&self, ended: Ended) {
        match &ended {
            Ended::Done => {}
            Ended::Cancelled => self.transfer.cancelled.store(true, Ordering::Relaxed),
            Ended::Failed(error) => yassh_gpui::logger::warn("DragOut", error),
        }
        self.transfer.finish(matches!(ended, Ended::Failed(_)));
    }
}

fn check_cancelled(transfer: &Transfer) -> io::Result<()> {
    if transfer.cancelled.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    Ok(())
}

struct DragReader {
    reader: Box<dyn AsyncRead + Unpin + Send>,
    source_runtime: Handle,
    transfer: Transfer,
    item: TransferItem,
    remaining: u64,
}

impl Read for DragReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        check_cancelled(&self.transfer)?;
        let bytes = self.source_runtime.block_on(self.reader.read(buffer))?;
        check_cancelled(&self.transfer)?;
        if bytes as u64 > self.remaining || (bytes == 0 && self.remaining != 0) {
            return Err(io::Error::other("Remote file size changed during drag-out"));
        }
        self.remaining -= bytes as u64;
        self.item.add_bytes(bytes as u64);
        Ok(bytes)
    }
}
