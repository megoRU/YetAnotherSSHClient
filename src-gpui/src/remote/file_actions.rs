use super::*;
use std::path::{Path, PathBuf};
use yassh_gpui::{
    paths,
    sftp::transfer::{self, Direction, TransferContext},
};

#[derive(Clone)]
pub(super) enum FileAction {
    CreateDirectory,
    Rename(String),
    Permissions { name: String, mode: u32 },
    Delete { name: String, directory: bool },
    Upload,
    Download { name: String, directory: bool },
}

pub(super) enum FileDialog {
    Edit {
        action: FileAction,
        input: Entity<InputState>,
    },
    Delete {
        name: String,
        path: String,
        directory: bool,
        focus: FocusHandle,
    },
}

fn remote_path(parent: &str, name: &str) -> Result<String, String> {
    if parent.is_empty()
        || name.is_empty()
        || matches!(name, "." | "..")
        || name.contains(['/', '\0'])
    {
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
        let remote = &self.remotes[&tab];
        if remote.pending.is_some() || remote.dir.path.is_empty() || remote.browser.dialog.is_some()
        {
            return;
        }
        let parent = remote.dir.path.clone();
        match action {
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
            FileAction::Delete { name, directory } => {
                let Ok(path) = remote_path(&parent, &name) else {
                    return;
                };
                let focus = cx.focus_handle();
                focus.focus(w, cx);
                let remote = self.remotes.get_mut(&tab).unwrap();
                remote.error = None;
                remote.browser.dialog = Some(FileDialog::Delete {
                    name,
                    path,
                    directory,
                    focus,
                });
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
                            this.upload_files(tab, parent, paths, w, cx);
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
                    self.remotes.get_mut(&tab).unwrap().error =
                        Some("errors.invalidRemoteFilename".into());
                    cx.notify();
                    return;
                }
                let Some(home) = paths::home_dir() else {
                    return;
                };
                let picker = cx.prompt_for_new_path(&home, Some(&name));
                cx.spawn_in(w, async move |view, cx| {
                    if let Ok(Ok(Some(path))) = picker.await {
                        let _ = view.update_in(cx, |this, w, cx| {
                            this.download_file(tab, remote, path, name, directory, w, cx);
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
        let Some(FileDialog::Delete {
            path, directory, ..
        }) = &remote.browser.dialog
        else {
            return;
        };
        let (path, directory) = (path.clone(), *directory);
        self.mutate_files(
            tab,
            remote.dir.path.clone(),
            true,
            move |sftp| async move { files::remove(&sftp, &path, directory).await },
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
                let entries = files::readdir(&sftp, &parent).await;
                Ok((parent, result, entries))
            },
            move |this, (parent, result, entries), w, cx| {
                let remote = this.remotes.get_mut(&tab).unwrap();
                if remote.dir.path == parent {
                    match entries {
                        Ok(entries) => {
                            remote.dir.entries = entries;
                            remote.browser.clear_selection();
                        }
                        Err(error) => remote.error = Some(error),
                    }
                }
                if let Err(error) = result {
                    remote.browser.finish_transfer(true);
                    remote.error = Some(error);
                } else if close_dialog && remote.browser.dialog.is_some() {
                    remote.browser.dialog = None;
                    if this.page == Page::Remote(tab) {
                        remote.focus_sftp_content(w, cx);
                    }
                }
            },
            w,
            cx,
        );
    }

    fn transfer_context(&self, tab: usize, direction: Direction) -> TransferContext {
        let app = self.services.backend.host.clone();
        TransferContext {
            batcher: std::sync::Arc::new(yassh_gpui::sftp::progress::ProgressBatcher::new()),
            app,
            transfer_id: paths::new_uuid(),
            session_id: format!("gpui-{tab}"),
            direction,
            is_active: std::sync::Arc::new(|| true),
            aggregate: None,
            group_cleanup_paths: None,
        }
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
        if remote.pending.is_some() || remote.browser.dialog.is_some() || paths.is_empty() {
            return;
        }
        let label = paths
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy())
            .collect::<Vec<_>>()
            .join(", ");
        remote.browser.transfers.push(browser::Transfer {
            label,
            upload: true,
            status: browser::TransferStatus::Active,
        });
        let context = self.transfer_context(tab, Direction::Upload);
        let directory = parent.clone();
        self.mutate_files(
            tab,
            parent,
            false,
            move |sftp| async move {
                for path in paths {
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .ok_or("errors.invalidRemoteFilename")?;
                    let destination = remote_path(&directory, name)?;
                    ensure_absent(&sftp, &destination).await?;
                    let temporary = utils::temp_remote_path(&destination, &context.transfer_id);
                    let source = path.to_str().ok_or("errors.invalidRemoteFilename")?;
                    let result = async {
                        transfer::put_file(&context, &sftp, source, &temporary).await?;
                        ensure_absent(&sftp, &destination).await?;
                        files::rename(&sftp, &temporary, &destination).await
                    }
                    .await;
                    if result.is_err() {
                        let _ = sftp.remove_file(temporary).await;
                    }
                    result?;
                }
                Ok(())
            },
            w,
            cx,
        );
    }

    fn download_file(
        &mut self,
        tab: usize,
        path: String,
        destination: PathBuf,
        name: String,
        directory: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get_mut(&tab) else {
            return;
        };
        let Phase::Ready(connection) = &remote.phase else {
            return;
        };
        if remote.pending.is_some() || remote.browser.dialog.is_some() {
            return;
        }
        let connection = connection.clone();
        remote.browser.transfers.push(browser::Transfer {
            label: name,
            upload: false,
            status: browser::TransferStatus::Active,
        });
        let context = self.transfer_context(tab, Direction::Download);
        self.request(
            tab,
            async move {
                let sftp = subsystem::open_subsystem(&connection)
                    .await
                    .map_err(|_| "errors.sftpClientNotFound".to_owned())?;
                let parent = destination.parent().unwrap_or_else(|| Path::new("."));
                let temporary_path = parent.join(format!(".yassh-{}.part", context.transfer_id));
                if directory {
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
                    directory,
                };
                if directory {
                    transfer::download_recursive(&context, &sftp, &path, &temporary.path).await?;
                } else {
                    let path_on_disk = temporary
                        .path
                        .to_str()
                        .ok_or("errors.invalidRemoteFilename")?;
                    transfer::get_file(&context, &sftp, &path, path_on_disk).await?;
                }
                std::fs::rename(&temporary.path, destination).map_err(|error| error.to_string())?;
                Ok(())
            },
            |_, (), _, _| {},
            w,
            cx,
        );
    }
}

async fn ensure_absent(sftp: &russh_sftp::client::SftpSession, path: &str) -> Result<(), String> {
    match sftp.symlink_metadata(path.to_owned()).await {
        Ok(_) => Err("gpui.sftpNameExists".into()),
        Err(error) if utils::is_no_such_file(&error.to_string()) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
