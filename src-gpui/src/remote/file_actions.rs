use super::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use tokio::sync::{mpsc, oneshot};
use yassh_gpui::{
    paths,
    sftp::{
        progress::{AggregateState, ProgressBatcher},
        transfer::{self, Direction, TransferContext},
    },
};

mod editor;

#[derive(Clone)]
pub(super) enum FileAction {
    Open(String),
    OpenWith(String),
    CreateDirectory,
    Rename(String),
    Permissions { name: String, mode: u32 },
    Delete(Vec<(String, bool)>),
    Upload,
    Download { name: String, directory: bool },
    DownloadSelected(Vec<(String, bool)>),
}

pub(super) enum FileDialog {
    Application {
        name: String,
        application: String,
        // None — предложить заменить или удалить недоступную ассоциацию.
        remember: Option<bool>,
        focus: FocusHandle,
    },
    Updates {
        entries: Vec<EditChoice>,
        focus: FocusHandle,
    },
    Edit {
        action: FileAction,
        input: Entity<InputState>,
    },
    Delete {
        entries: Vec<(String, String, bool)>,
        focus: FocusHandle,
    },
    Overwrite(OverwritePrompt),
}

pub(super) struct EditChoice {
    pub file: Arc<transfer::WatchedFile>,
    pub selected: bool,
}

pub(crate) struct UploadConflict {
    pub path: String,
    pub directory: bool,
    pub selected: bool,
}

pub(crate) struct OverwritePrompt {
    pub entries: Vec<UploadConflict>,
    pub focus: FocusHandle,
    decision: oneshot::Sender<Vec<bool>>,
}

pub(crate) type UploadQuestion = (Vec<UploadConflict>, oneshot::Sender<Vec<bool>>);

pub(crate) fn ask_overwrite(
    prompts: &mpsc::UnboundedSender<UploadQuestion>,
    paths: impl Iterator<Item = (String, bool)>,
) -> Option<oneshot::Receiver<Vec<bool>>> {
    let mut entries: Vec<_> = paths
        .map(|(path, directory)| UploadConflict {
            path,
            directory,
            selected: false,
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    if entries.len() == 1 {
        entries[0].selected = true;
    }
    let (submit, selection) = oneshot::channel();
    prompts.send((entries, submit)).ok()?;
    Some(selection)
}

impl OverwritePrompt {
    pub fn submit(self, all: bool) {
        let _ = self
            .decision
            .send(self.entries.iter().map(|e| all || e.selected).collect());
    }
}

fn remote_path(parent: &str, name: &str) -> Result<String, String> {
    if parent.is_empty() || !utils::valid_remote_filename(name) {
        return Err("errors.invalidRemoteFilename".into());
    }
    Ok(utils::normalize_remote_path(&format!("{parent}/{name}")))
}

pub(super) fn permission_mode(value: &str) -> Option<u32> {
    if value.is_empty() || value.len() > 4 {
        return None;
    }
    if !value.bytes().all(|byte| matches!(byte, b'0'..=b'7')) {
        return None;
    }
    u32::from_str_radix(value, 8).ok()
}

struct DownloadTemp {
    path: PathBuf,
    directory: bool,
}

impl Drop for DownloadTemp {
    fn drop(&mut self) {
        if self.directory {
            let _ = std::fs::remove_dir_all(&self.path);
        } else {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Client {
    pub(super) fn drop_external_files(
        &mut self,
        tab: usize,
        target: &str,
        paths: &ExternalPaths,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page != Page::Remote(tab) || !self.accepts_external_file_drop() {
            return;
        }
        self.upload_files(tab, target.to_owned(), paths.paths().to_vec(), w, cx);
    }

    pub(super) fn set_sftp_directory(
        &mut self,
        tab: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = &self.remotes[&tab];
        if remote.pending.is_some() || remote.dir.path.is_empty() {
            return;
        }
        let profile = remote.profile(cx);
        let path = (profile.sftp_default_directory.as_ref() != Some(&remote.dir.path))
            .then(|| remote.dir.path.clone());
        if self
            .config
            .favorites
            .iter()
            .any(|server| catalog::same_server(server, &profile))
            && !self.edit_catalog(
                |config| {
                    if let Some(server) = config
                        .favorites
                        .iter_mut()
                        .find(|server| catalog::same_server(server, &profile))
                    {
                        server.sftp_default_directory.clone_from(&path);
                    }
                },
                cx,
            )
        {
            self.remotes.get_mut(&tab).unwrap().error = self.home_state.notice.map(str::to_owned);
            return;
        }
        let remote = self.remotes.get_mut(&tab).unwrap();
        if let Some(server) = &mut remote.saved {
            server.sftp_default_directory = path;
        } else {
            remote.draft.directory.update(cx, |input, cx| {
                input.set_value(path.unwrap_or_default(), w, cx)
            });
        }
        cx.notify();
    }

    pub(super) fn start_file_action(
        &mut self,
        tab: usize,
        action: FileAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get(&tab) else {
            return;
        };
        let Phase::Ready(connection) = &remote.phase else {
            return;
        };
        if remote.pending.is_some() || remote.dir.path.is_empty() || remote.browser.dialog.is_some()
        {
            return;
        }
        // Пока открыт системный диалог, вкладка может сменить папку или переподключиться.
        let handle = connection.handle.clone();
        let still_current = move |client: &Self, directory: &str| {
            client.remotes.get(&tab).is_some_and(|remote| {
                remote.dir.path == directory
                    && matches!(&remote.phase, Phase::Ready(conn) if Arc::ptr_eq(&handle, &conn.handle))
            })
        };
        let parent = remote.dir.path.clone();
        match action {
            FileAction::Open(name) => {
                let extension = utils::normalized_extension(&name);
                let application = self.config.file_associations.get(&extension)
                    .filter(|app| !extension.is_empty() && !app.is_empty()).cloned();
                self.open_sftp_file(tab, name, application, false, w, cx);
            }
            FileAction::OpenWith(name) => self.pick_sftp_application(tab, name, w, cx),
            FileAction::CreateDirectory
            | FileAction::Rename(_)
            | FileAction::Permissions { .. } => {
                let value = match &action {
                    FileAction::Rename(name) => name.clone(),
                    FileAction::Permissions { mode, .. } => format!("{:03o}", mode & 0o7777),
                    _ => String::new(),
                };
                let field = input(value, false, w, cx);
                let placeholder =
                    matches!(action, FileAction::CreateDirectory).then(|| self.t("sftp.newFolder"));
                field.update(cx, |field, cx| {
                    if let Some(placeholder) = placeholder {
                        field.set_placeholder(placeholder, w, cx);
                    }
                    field.focus(w, cx);
                });
                cx.subscribe_in(&field, w, move |this, _, event, w, cx| {
                    if this.page == Page::Remote(tab)
                        && matches!(event, InputEvent::PressEnter { .. })
                    {
                        this.submit_file_dialog(tab, w, cx);
                    }
                    cx.notify();
                })
                .detach();
                let remote = self.remotes.get_mut(&tab).unwrap();
                remote.error = None;
                remote.browser.dialog = Some(FileDialog::Edit {
                    action,
                    input: field,
                });
            }
            FileAction::Delete(items) => {
                let entries: Result<Vec<_>, _> = items
                    .into_iter()
                    .map(|(name, directory)| {
                        Ok::<_, String>((name.clone(), remote_path(&parent, &name)?, directory))
                    })
                    .collect();
                let Ok(entries) = entries else { return };
                if entries.is_empty() {
                    return;
                }
                let focus = cx.focus_handle();
                focus.focus(w, cx);
                let remote = self.remotes.get_mut(&tab).unwrap();
                remote.error = None;
                remote.browser.dialog = Some(FileDialog::Delete { entries, focus });
            }
            FileAction::Upload => {
                let picker = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: true,
                    prompt: Some(self.t("sftp.upload").into()),
                });
                cx.spawn_in(w, async move |view, cx| {
                    if let Ok(Ok(Some(paths))) = picker.await {
                        let _ = view.update_in(cx, |this, w, cx| {
                            if still_current(this, &parent) {
                                this.upload_files(tab, parent, paths, w, cx);
                            }
                        });
                    }
                })
                .detach();
            }
            FileAction::Download { name, directory } => {
                let Ok(remote) = remote_path(&parent, &name) else {
                    return;
                };
                if utils::validate_local_filename(&name).is_err() {
                    self.notify_error("common.error", "errors.invalidRemoteFilename", cx);
                    return;
                }
                let Some(home) = paths::home_dir() else {
                    return;
                };
                let picker = cx.prompt_for_new_path(&home, Some(&name));
                cx.spawn_in(w, async move |view, cx| {
                    if let Ok(Ok(Some(path))) = picker.await {
                        let _ = view.update_in(cx, |this, w, cx| {
                            if !still_current(this, &parent) {
                                return;
                            }
                            this.download_files(
                                tab,
                                vec![Download {
                                    remote,
                                    path,
                                    name,
                                    directory,
                                    overwrite: true,
                                }],
                                w,
                                cx,
                            );
                        });
                    }
                })
                .detach();
            }
            FileAction::DownloadSelected(entries) => {
                let picker = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(self.t("sftp.download").into()),
                });
                cx.spawn_in(w, async move |view, cx| {
                    if let Ok(Ok(Some(paths))) = picker.await
                        && let Some(path) = paths.first()
                    {
                        let files = entries
                            .into_iter()
                            .filter_map(|(name, directory)| {
                                utils::validate_local_filename(&name).ok()?;
                                Some(Download {
                                    remote: remote_path(&parent, &name).ok()?,
                                    path: path.join(&name),
                                    name,
                                    directory,
                                    overwrite: false,
                                })
                            })
                            .collect();
                        let _ = view.update_in(cx, |this, w, cx| {
                            if still_current(this, &parent) {
                                this.download_files(tab, files, w, cx);
                            }
                        });
                    }
                })
                .detach();
            }
        }
        cx.notify();
    }

    pub(super) fn submit_file_dialog(
        &mut self,
        tab: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get_mut(&tab) else {
            return;
        };
        if remote.pending.is_some() {
            return;
        }
        let Some(FileDialog::Edit { action, input }) = remote.browser.dialog.as_ref() else {
            return;
        };
        let parent = remote.dir.path.clone();
        let value = input.read(cx).value();
        let mode = if matches!(action, FileAction::Permissions { .. }) {
            let Some(mode) = permission_mode(&value) else {
                remote.error = Some("gpui.sftpInvalidMode".into());
                cx.notify();
                return;
            };
            mode
        } else {
            0
        };
        let name = match action {
            FileAction::Permissions { name, .. } => name,
            _ => value.as_ref(),
        };
        let path = match remote_path(&parent, name) {
            Ok(path) => path,
            Err(error) => {
                remote.error = Some(error);
                cx.notify();
                return;
            }
        };
        let action = action.clone();
        let directory = parent.clone();
        self.mutate_files(
            tab,
            parent,
            true,
            move |sftp| async move {
                match action {
                    FileAction::CreateDirectory => files::mkdir(&sftp, &path).await,
                    FileAction::Rename(name) => {
                        let old = remote_path(&directory, &name)?;
                        if old == path {
                            return Ok(());
                        }
                        ensure_absent(&sftp, &path).await?;
                        files::rename(&sftp, &old, &path).await
                    }
                    FileAction::Permissions { .. } => files::chmod(&sftp, &path, mode).await,
                    _ => unreachable!(),
                }
            },
            w,
            cx,
        );
    }

    pub(super) fn confirm_file_delete(
        &mut self,
        tab: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get(&tab) else {
            return;
        };
        let Some(FileDialog::Delete { entries, .. }) = &remote.browser.dialog else {
            return;
        };
        let entries = entries.clone();
        self.mutate_files(
            tab,
            remote.dir.path.clone(),
            true,
            move |sftp| async move {
                let mut first_error = None;
                for (_, path, directory) in entries {
                    if let Err(error) = files::remove(&sftp, &path, directory).await {
                        first_error.get_or_insert(error);
                    }
                }
                first_error.map_or(Ok(()), Err)
            },
            w,
            cx,
        );
    }

    fn mutate_files<F, Fut>(
        &mut self,
        tab: usize,
        parent: String,
        close_dialog: bool,
        operation: F,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(std::sync::Arc<russh_sftp::client::SftpSession>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let Some(remote) = self.remotes.get(&tab) else {
            return;
        };
        let Phase::Ready(connection) = &remote.phase else {
            return;
        };
        let connection = connection.clone();
        self.request(
            tab,
            async move {
                let sftp = subsystem::open_subsystem(&connection)
                    .await
                    .map_err(|_| "errors.sftpClientNotFound".to_owned())?;
                let sftp = std::sync::Arc::new(sftp);
                let result = operation(sftp.clone()).await;
                let entries = files::readdir_for_browser(&sftp, &parent).await;
                Ok((parent, result, entries))
            },
            move |this, (parent, result, entries), w, cx| {
                let remote = this.remotes.get_mut(&tab).unwrap();
                if matches!(remote.browser.dialog, Some(FileDialog::Overwrite(_))) {
                    remote.browser.dialog = None;
                    if this.page == Page::Remote(tab) {
                        remote.focus_sftp_content(w, cx);
                    }
                }
                let mut listing_error = None;
                if remote.dir.path == parent {
                    match entries {
                        Ok(entries) => {
                            if result.is_err()
                                && let Some(FileDialog::Delete {
                                    entries: targets, ..
                                }) = &mut remote.browser.dialog
                            {
                                targets.retain(|(name, _, _)| {
                                    entries.iter().any(|entry| &entry.filename == name)
                                });
                                if targets.is_empty() {
                                    remote.browser.dialog = None;
                                }
                            }
                            remote.dir.entries = entries.into();
                            remote.browser.clear_selection();
                        }
                        Err(error) => listing_error = Some(error),
                    }
                }
                if let Err(error) = result {
                    this.notify_error("common.error", &error, cx);
                    return;
                } else if close_dialog && remote.browser.dialog.is_some() {
                    remote.browser.dialog = None;
                    if this.page == Page::Remote(tab) {
                        remote.focus_sftp_content(w, cx);
                    }
                }
                if let Some(error) = listing_error {
                    this.notify_error("common.error", &error, cx);
                }
            },
            w,
            cx,
        );
    }

    fn upload_files(
        &mut self,
        tab: usize,
        parent: String,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get_mut(&tab) else {
            return;
        };
        if !remote.accepts_external_file_drop() || paths.is_empty() {
            return;
        }
        let group = browser::Transfer::new(
            Direction::Upload,
            paths.iter().map(|path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            }),
        );
        let group = group.start(&mut remote.browser.transfers);
        self.watch_transfer(tab, &group, cx);
        let app = self.services.backend.host.clone();
        let directory = parent.clone();
        let cancelled = group.cancelled.clone();
        let (show_prompt, prompt) = mpsc::unbounded_channel();
        self.mutate_files(
            tab,
            parent,
            false,
            move |sftp| async move {
                let mut first_error = None;
                let mut fresh = Vec::new();
                let mut conflicts = Vec::new();
                for (path, item) in paths.into_iter().zip(group.items.iter()) {
                    if group.cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    match prepare_upload(&sftp, &directory, path, item).await {
                        Ok((upload, true)) => conflicts.push((upload, item)),
                        Ok((upload, false)) => fresh.push((upload, item)),
                        Err(error) => complete_item(item, Err(error), &mut first_error),
                    }
                }

                let mut decision = ask_overwrite(
                    &show_prompt,
                    conflicts
                        .iter()
                        .map(|(upload, _)| (upload.destination.clone(), upload.directory)),
                );

                for (replace, batch) in [(false, fresh), (true, conflicts)] {
                    if batch.is_empty() || group.cancelled.load(Ordering::Relaxed) {
                        continue;
                    }
                    let selection = if replace && let Some(decision) = decision.take() {
                        decision.await.unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    for (index, (upload, item)) in batch.into_iter().enumerate() {
                        if group.cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        if replace && !selection.get(index).copied().unwrap_or(false) {
                            item.finish(browser::TransferStatus::Cancelled);
                            continue;
                        }
                        let mut context =
                            transfer_context(&app, tab, Direction::Upload, &group, item);
                        let result = upload_item(&mut context, &sftp, &upload, replace).await;
                        complete_item(item, result, &mut first_error);
                    }
                }
                group.finish(false);
                first_error.map_or(Ok(()), Err)
            },
            w,
            cx,
        );
        self.watch_upload_conflicts(tab, prompt, cancelled, w, cx);
    }

    pub(crate) fn watch_upload_conflicts(
        &self,
        tab: usize,
        mut prompts: mpsc::UnboundedReceiver<UploadQuestion>,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let request = self
            .remotes
            .get(&tab)
            .and_then(|r| r.pending.as_ref())
            .map(|task| task.id());
        cx.spawn_in(w, async move |owner, cx| {
            while let Some((entries, decision)) = prompts.recv().await {
                let _ = owner.update_in(cx, |this, w, cx| {
                    // Dropping the waiting upload also closes its decision receiver.
                    if cancelled.load(Ordering::Relaxed) || decision.is_closed() {
                        return;
                    }
                    let focus = cx.focus_handle();
                    let prompt = OverwritePrompt {
                        entries,
                        focus: focus.clone(),
                        decision,
                    };
                    if let Some(state) = this.s3_tabs.get_mut(&tab) {
                        state.overwrite = Some(prompt);
                    } else if let Some(remote) = this.remotes.get_mut(&tab)
                        && remote.pending.as_ref().map(|task| task.id()) == request
                        && remote.browser.dialog.is_none()
                    {
                        remote.browser.dialog = Some(FileDialog::Overwrite(prompt));
                    } else {
                        return;
                    }
                    if this.page == Page::Remote(tab) {
                        focus.focus(w, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn download_files(
        &mut self,
        tab: usize,
        files: Vec<Download>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get_mut(&tab) else {
            return;
        };
        let Phase::Ready(connection) = &remote.phase else {
            return;
        };
        if remote.pending.is_some() || remote.browser.dialog.is_some() || files.is_empty() {
            return;
        }
        let connection = connection.clone();
        let group = browser::Transfer::new(
            Direction::Download,
            files.iter().map(|file| file.name.clone()),
        );
        let group = group.start(&mut remote.browser.transfers);
        self.watch_transfer(tab, &group, cx);
        let app = self.services.backend.host.clone();
        self.request(
            tab,
            async move {
                let sftp = subsystem::open_subsystem(&connection)
                    .await
                    .map_err(|_| "errors.sftpClientNotFound".to_owned())?;
                let mut first_error = None;
                for (file, item) in files.into_iter().zip(group.items.iter()) {
                    if group.cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    let mut context =
                        transfer_context(&app, tab, Direction::Download, &group, item);
                    let result = download_item(&mut context, &sftp, file).await;
                    complete_item(item, result, &mut first_error);
                }
                group.finish(false);
                first_error.map_or(Ok(()), Err)
            },
            |_, (), _, _| {},
            w,
            cx,
        );
    }
}

struct Download {
    remote: String,
    path: PathBuf,
    name: String,
    directory: bool,
    overwrite: bool,
}

struct Upload {
    path: PathBuf,
    destination: String,
    directory: bool,
    mode: Option<u32>,
}

async fn prepare_upload(
    sftp: &russh_sftp::client::SftpSession,
    parent: &str,
    path: PathBuf,
    item: &browser::TransferItem,
) -> Result<(Upload, bool), String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("errors.invalidRemoteFilename")?;
    let destination = remote_path(parent, name)?;
    let metadata = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(|error| error.to_string())?;
    if metadata.is_file() {
        item.set_total(metadata.len());
    }
    let exists = remote_path_exists(sftp, &destination).await?;
    Ok((
        Upload {
            path,
            destination,
            directory: metadata.is_dir(),
            mode: None,
        },
        exists,
    ))
}

fn transfer_context(
    app: &yassh_gpui::mcp_host::AppHandle,
    tab: usize,
    direction: Direction,
    group: &browser::Transfer,
    item: &browser::TransferItem,
) -> TransferContext {
    let update = item.clone();
    let cancelled = group.cancelled.clone();
    TransferContext {
        batcher: Arc::new(ProgressBatcher::with_listener(move |progress| {
            update.update(progress)
        })),
        app: app.clone(),
        transfer_id: item.id.clone(),
        session_id: format!("gpui-{tab}"),
        direction,
        is_active: Arc::new(move || !cancelled.load(Ordering::Relaxed)),
        aggregate: None,
        group_cleanup_paths: None,
    }
}

fn complete_item(
    item: &browser::TransferItem,
    result: Result<bool, String>,
    first_error: &mut Option<String>,
) {
    use browser::TransferStatus::*;
    item.finish(match result {
        Ok(true) => Done,
        Ok(false) => Cancelled,
        Err(error) => {
            first_error.get_or_insert(error);
            Failed
        }
    });
}

async fn upload_item(
    context: &mut TransferContext,
    sftp: &russh_sftp::client::SftpSession,
    upload: &Upload,
    replace: bool,
) -> Result<bool, String> {
    let destination = &upload.destination;
    if !replace {
        ensure_absent(sftp, destination).await?;
    }
    let temporary = utils::temp_remote_path(destination, &context.transfer_id);
    ensure_absent(sftp, &temporary).await?;
    if upload.directory {
        context.aggregate = Some(AggregateState::new(
            destination,
            utils::local_folder_size(&upload.path).await,
        ));
    }
    if !context.active() {
        return Ok(false);
    }
    let result = async {
        let outcome =
            transfer::upload_recursive(context, sftp, &upload.path, &temporary, true).await?;
        if !context.active() || outcome.cancelled == Some(true) {
            return Ok(false);
        }
        if replace {
            if let Some(mode) = upload.mode {
                files::chmod(sftp, &temporary, mode & 0o777).await?;
                if !context.active() {
                    return Ok(false);
                }
            }
            utils::promote_remote_path(sftp, &temporary, destination).await?;
        } else {
            ensure_absent(sftp, destination).await?;
            if !context.active() {
                return Ok(false);
            }
            files::rename(sftp, &temporary, destination).await?;
        }
        Ok(true)
    }
    .await;
    if result != Ok(true) {
        utils::remove_remote_path(sftp, &temporary).await;
    }
    result
}

async fn download_item(
    context: &mut TransferContext,
    sftp: &russh_sftp::client::SftpSession,
    file: Download,
) -> Result<bool, String> {
    let check_destination = || {
        if !file.overwrite && file.path.symlink_metadata().is_ok() {
            return Err("gpui.sftpNameExists".to_owned());
        }
        Ok(())
    };
    check_destination()?;
    let parent = file.path.parent().unwrap_or_else(|| Path::new("."));
    let temporary_path = parent.join(format!(".yassh-{}.part", context.transfer_id));
    if file.directory {
        let metadata = sftp
            .symlink_metadata(file.remote.clone())
            .await
            .map_err(|error| error.to_string())?;
        if !utils::is_dir(&metadata) {
            return Err(yassh_gpui::i18n::t(
                "sftp.directoryChanged",
                &[("path", &file.remote)],
            ));
        }
        context.aggregate = Some(AggregateState::new(
            &file.remote,
            utils::remote_folder_size(sftp, &file.remote, 0).await,
        ));
    }
    if !context.active() {
        return Ok(false);
    }
    if file.directory {
        std::fs::create_dir(&temporary_path).map_err(|error| error.to_string())?;
    } else {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
            .map_err(|error| error.to_string())?;
    }
    let temporary = DownloadTemp {
        path: temporary_path,
        directory: file.directory,
    };
    if file.directory {
        let result =
            transfer::download_recursive(context, sftp, &file.remote, &temporary.path).await;
        if !context.active() {
            return Ok(false);
        }
        if result?.cancelled == Some(true) {
            return Ok(false);
        }
    } else {
        let path_on_disk = temporary
            .path
            .to_str()
            .ok_or("errors.invalidRemoteFilename")?;
        let result = transfer::get_file(context, sftp, &file.remote, path_on_disk).await;
        if !context.active() {
            return Ok(false);
        }
        result?;
    }
    check_destination()?;
    std::fs::rename(&temporary.path, file.path).map_err(|error| error.to_string())?;
    Ok(true)
}

async fn ensure_absent(sftp: &russh_sftp::client::SftpSession, path: &str) -> Result<(), String> {
    if remote_path_exists(sftp, path).await? {
        return Err("gpui.sftpNameExists".into());
    }
    Ok(())
}

async fn remote_path_exists(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
) -> Result<bool, String> {
    match sftp.symlink_metadata(path.to_owned()).await {
        Ok(_) => Ok(true),
        Err(error) if utils::is_no_such_file(&error.to_string()) => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}
