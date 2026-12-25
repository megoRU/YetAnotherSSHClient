use super::*;
use transfer::WatchedFile;

impl Client {
    pub(in crate::remote) fn pick_sftp_application(
        &mut self,
        tab: usize,
        name: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = &self.remotes[&tab];
        let Phase::Ready(connection) = &remote.phase else {
            return;
        };
        let handle = connection.handle.clone();
        let directory = remote.dir.path.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(self.t("sftp.openWith").into()),
        });
        cx.spawn_in(w, async move |owner, cx| {
            let result = picker.await;
            let _ = owner.update_in(cx, |this, w, cx| {
                let Some(remote) = this.remotes.get_mut(&tab) else { return };
                if !matches!(&remote.phase, Phase::Ready(current) if Arc::ptr_eq(&handle, &current.handle))
                    || remote.dir.path != directory || remote.pending.is_some() || remote.browser.dialog.is_some()
                {
                    return;
                }
                let application = match result {
                    Ok(Ok(Some(mut paths))) => paths.pop(),
                    Ok(Ok(None)) => None,
                    _ => return this.notify_error("sftp.openWith", "common.error", cx),
                };
                let Some(path) = application else { return };
                let application = path.to_string_lossy().into_owned();
                if utils::normalized_extension(&name).is_empty() {
                    this.open_sftp_file(tab, name, Some(application), false, w, cx);
                    return;
                }
                let focus = cx.focus_handle();
                remote.browser.dialog = Some(FileDialog::Application {
                    name, application, remember: Some(true), focus,
                });
                if this.page == Page::Remote(tab) {
                    remote.focus_sftp_content(w, cx);
                }
                cx.notify();
            });
        }).detach();
    }

    pub(in crate::remote) fn open_sftp_file(
        &mut self,
        tab: usize,
        name: String,
        application: Option<String>,
        remember: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remotes.get_mut(&tab).unwrap();
        let Phase::Ready(connection) = &remote.phase else {
            return;
        };
        let Ok(path) = remote_path(&remote.dir.path, &name) else {
            return;
        };
        if utils::validate_local_filename(&name).is_err() {
            return self.notify_error("common.error", "errors.invalidRemoteFilename", cx);
        }
        if application.is_none() && utils::is_executable_file(&name) {
            return self.notify_error("common.error", "errors.executableFileBlocked", cx);
        }
        let connection = connection.clone();
        let group = browser::Transfer::new(Direction::Download, [name.clone()]);
        let group = group.start(&mut remote.browser.transfers);
        self.watch_transfer(tab, &group, cx);
        let context = transfer_context(
            &self.services.backend.host,
            tab,
            Direction::Download,
            &group,
            &group.items[0],
        );
        let program = application.clone();
        let filename = name.clone();
        self.request(
            tab,
            async move {
                let sftp = subsystem::open_subsystem(&connection)
                    .await
                    .map_err(|_| "errors.sftpClientNotFound".to_owned())?;
                let result = transfer::download_and_watch(&context, &sftp, &path, &filename).await;
                if !context.active() {
                    group.finish(false);
                    return Ok(None);
                }
                let file = result?;
                let launched = launch_editor(&file, program.as_deref());
                group.finish(!launched);
                Ok(Some((file, launched)))
            },
            move |this, result, w, cx| {
                let Some((file, launched)) = result else {
                    return;
                };
                let extension = utils::normalized_extension(&name);
                let remote = this.remotes.get_mut(&tab).unwrap();
                if launched {
                    remote.browser.editors.push(Arc::new(file));
                    if remember
                        && !extension.is_empty()
                        && let Some(application) = application
                    {
                        this.config.file_associations.insert(extension, application);
                        this.save_preferences(cx);
                    }
                } else if let Some(application) = application
                    && this.config.file_associations.get(&extension) == Some(&application)
                {
                    remote.browser.dialog = Some(FileDialog::Application {
                        name,
                        application,
                        remember: None,
                        focus: cx.focus_handle(),
                    });
                    if this.page == Page::Remote(tab) {
                        remote.focus_sftp_content(w, cx);
                    }
                } else {
                    this.notify_error("sftp.open", "errors.selectedAppNotFound", cx);
                }
            },
            w,
            cx,
        );
    }

    // Опрос выполняется таймером текущего соединения. Пока занят канал или
    // открыт другой диалог, отметка об изменении остаётся у временной копии.
    pub(in crate::remote) fn collect_editor_changes(
        &mut self,
        tab: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remotes.get_mut(&tab).unwrap();
        let browser = &mut remote.browser;
        if browser.editors.is_empty()
            || remote.pending.is_some()
            || matches!(browser.dialog, Some(ref dialog) if !matches!(dialog, FileDialog::Updates { .. }))
        {
            return;
        }
        let mut added = false;
        browser.editors.retain(|file| {
            let closed = file.cancel.is_closed();
            if file.take_change() {
                let dialog = browser.dialog.get_or_insert_with(|| FileDialog::Updates {
                    entries: Vec::new(),
                    focus: cx.focus_handle(),
                });
                if let FileDialog::Updates { entries, .. } = dialog {
                    if let Some(entry) = entries
                        .iter_mut()
                        .find(|entry| entry.file.remote == file.remote)
                    {
                        entry.file = file.clone();
                    } else {
                        entries.push(EditChoice {
                            file: file.clone(),
                            selected: true,
                        });
                        added = true;
                    }
                }
            }
            // Если редактор уже закрылся, копия ещё может потребоваться для повтора.
            !closed || Arc::strong_count(file) > 1
        });
        if added {
            browser.dismiss_menu();
            if self.page == Page::Remote(tab) {
                remote.focus_sftp_content(w, cx);
            }
            cx.notify();
        }
    }

    pub(in crate::remote) fn upload_editor_changes(
        &mut self,
        tab: usize,
        files: Vec<Arc<WatchedFile>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remotes.get_mut(&tab).unwrap();
        if files.is_empty() || remote.pending.is_some() {
            return;
        }
        let parent = remote.dir.path.clone();
        // Если не удастся открыть канал, файлы останутся в очереди подтверждения.
        for file in &files {
            file.queue_change();
        }
        let group = browser::Transfer::new(
            Direction::Upload,
            files.iter().map(|file| {
                file.local
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            }),
        );
        let group = group.start(&mut remote.browser.transfers);
        self.watch_transfer(tab, &group, cx);
        let app = self.services.backend.host.clone();
        self.mutate_files(
            tab,
            parent,
            false,
            move |sftp| async move {
                let mut first_error = None;
                for (file, item) in files.into_iter().zip(group.items.iter()) {
                    file.take_change();
                    if group.cancelled.load(Ordering::Relaxed) {
                        continue;
                    }
                    let mut context = transfer_context(&app, tab, Direction::Upload, &group, item);
                    let result = upload_edit(&mut context, &sftp, &file).await;
                    if result.is_err() && context.active() {
                        file.queue_change();
                    }
                    complete_item(item, result, &mut first_error);
                }
                group.finish(false);
                first_error.map_or(Ok(()), Err)
            },
            w,
            cx,
        );
    }
}

async fn upload_edit(
    context: &mut TransferContext,
    sftp: &russh_sftp::client::SftpSession,
    file: &WatchedFile,
) -> Result<bool, String> {
    let local = tokio::fs::symlink_metadata(&file.local)
        .await
        .map_err(|err| err.to_string())?;
    if !local.is_file() {
        return Err("errors.invalidRemoteFilename".into());
    }
    // Замена должна затронуть цель ссылки, сохранив саму ссылку.
    let destination = files::realpath(sftp, &file.remote).await?;
    let metadata = sftp
        .symlink_metadata(destination.clone())
        .await
        .map_err(|err| err.to_string())?;
    if !matches!(metadata.permissions.unwrap_or(0) & 0o170000, 0 | 0o100000) {
        return Err("sftp.regularFileOnly".into());
    }
    let upload = Upload {
        path: file.local.clone(),
        destination,
        directory: false,
        mode: metadata.permissions,
    };
    upload_item(context, sftp, &upload, true).await
}

fn launch_editor(file: &WatchedFile, application: Option<&str>) -> bool {
    let path = file.local.to_string_lossy();
    if let Some(application) = application {
        let Ok(child) = utils::launch_application_for_file_tracked(application, &path) else {
            return false;
        };
        if let Some(mut child) = child {
            let cancel = file.cancel.clone();
            tokio::spawn(async move {
                let start = Instant::now();
                while !*cancel.borrow() {
                    match child.try_wait() {
                        Ok(None) => tokio::time::sleep(Duration::from_millis(500)).await,
                        _ => {
                            // Короткоживущий процесс мог передать файл уже запущенному редактору.
                            if start.elapsed() >= Duration::from_secs(2) {
                                cancel.send_replace(true);
                            }
                            break;
                        }
                    }
                }
            });
        }
        return true;
    }
    #[cfg(windows)]
    return utils::open_default_application_for_file(&path, file.cancel.clone()).is_ok();
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let Ok(mut child) = tokio::process::Command::new(opener)
            .arg(&file.local)
            .spawn()
        else {
            return false;
        };
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        true
    }
}
