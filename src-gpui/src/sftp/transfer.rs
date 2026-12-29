//! Передачи файлов SFTP — порт `sftp-transfer-worker.ts`,
//! `SftpUploadService.ts` и `SftpDownloadService.ts`.
//!
//! Каждая передача использует свой SFTP-канал и задачу Tokio.
//! Работа с диском выполняется через `spawn_blocking`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use serde::Serialize;
use crate::mcp_host::AppHandle;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::sftp::progress::{ratio_progress, AggregateState, ProgressBatcher, ProgressReporter};
use crate::sftp::utils;

/// Размер буфера чтения/записи при передаче файла.
const CHUNK: usize = 64 * 1024;

/// Направление передачи.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Upload => "upload",
            Direction::Download => "download",
        }
    }
}

/// Результат передачи (совпадает с `SftpUploadResult` / `SftpDownloadResult`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferOutcome {
    pub remote_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_dir: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<TransferOutcome>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// Контекст передачи: всё общее между upload/download.
pub struct TransferContext {
    pub app: AppHandle,
    pub session_id: String,
    pub transfer_id: String,
    pub direction: Direction,
    pub batcher: Arc<ProgressBatcher>,
    /// Признак активности; при `false` передача считается отменённой.
    pub is_active: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Агрегатор прогресса для многофайловой передачи.
    pub aggregate: Option<AggregateState>,
    /// Пути, созданные групповой загрузкой; очищаются вместе при отмене.
    pub group_cleanup_paths: Option<Arc<tokio::sync::Mutex<Vec<String>>>>,
}

impl TransferContext {
    /// Активна ли передача.
    pub fn active(&self) -> bool {
        (self.is_active)()
    }

    async fn record_group_cleanup_path(&self, path: String) {
        if let Some(paths) = &self.group_cleanup_paths {
            let mut paths = paths.lock().await;
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }

    /// Сообщает прогресс с троттлингом.
    pub async fn report(
        &self,
        reporter: &mut ProgressReporter,
        remote_path: &str,
        transferred: u64,
        total: u64,
        fallback: u32,
    ) {
        if !self.active() {
            return;
        }
        let (progress, transferred, total, path) = match self.aggregate.as_ref() {
            // У папки файлы идут по очереди, поэтому в агрегатор идёт только
            // приращение с прошлого отчёта по текущему файлу.
            Some(state) => {
                let (transferred, total, progress) = state.advance(reporter.count_delta(transferred));
                (progress, transferred, total, state.root_path().to_owned())
            }
            None => (
                ratio_progress(transferred, total, fallback),
                transferred,
                total,
                remote_path.to_owned(),
            ),
        };
        reporter
            .emit(
                &self.app,
                &self.batcher,
                &path,
                progress,
                Some(transferred),
                Some(total),
            )
            .await;
    }
}

/// Загрузка одного файла на сервер.
///
/// `remote_path` — временный путь; промоут делает вызывающий код.
pub async fn put_file(
    context: &TransferContext,
    sftp: &SftpSession,
    local_path: &str,
    remote_path: &str,
) -> Result<u64, String> {
    let metadata_path = PathBuf::from(local_path);
    let metadata = tokio::task::spawn_blocking(move || std::fs::symlink_metadata(metadata_path))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err(crate::i18n::t("errors.symlinkUploadNotSupported", &[]));
    }
    let total = metadata.len();

    let mut file = sftp.create(remote_path.to_owned()).await.map_err(|err| err.to_string())?;

    let local = PathBuf::from(local_path);
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let reader_local = local.clone();

    // Чтение локального файла уходит в отдельный поток, чтобы медленный диск
    // не блокировал сетевые запросы SFTP.
    let reader = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        use std::io::Read as _;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            // FILE_FLAG_OPEN_REPARSE_POINT: open the link itself so it can be
            // rejected instead of following a Windows reparse point.
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let mut handle = options.open(reader_local)?;
        let opened_metadata = handle.metadata()?;
        if !opened_metadata.is_file() || opened_metadata.file_type().is_symlink() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Not a regular file"));
        }
        let mut buffer = vec![0u8; CHUNK];
        loop {
            let read = handle.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            if sender.blocking_send(buffer[..read].to_vec()).is_err() {
                break;
            }
        }
        Ok(())
    });

    let mut transferred = 0u64;
    let mut reporter = ProgressReporter::new(&context.session_id, &context.transfer_id, "upload");
    while let Some(chunk) = receiver.recv().await {
        if !context.active() {
            return Err("Transfer cancelled".to_owned());
        }
        file.write_all(&chunk).await.map_err(|err| err.to_string())?;
        transferred += chunk.len() as u64;
        context.report(&mut reporter, remote_path, transferred, total, 100).await;
    }

    // Ошибка чтения локального файла не должна теряться за `Ok` от канала.
    match reader.await {
        Ok(Ok(())) => {}
        Ok(Err(err)) if is_local_link_rejection(&err) => {
            return Err(crate::i18n::t("errors.symlinkUploadNotSupported", &[]));
        }
        Ok(Err(err)) => return Err(err.to_string()),
        Err(err) => return Err(err.to_string()),
    }

    file.flush().await.map_err(|err| err.to_string())?;
    file.close().await.map_err(|err| err.to_string())?;

    context
        .report(&mut reporter, remote_path, transferred, total, 100)
        .await;
    Ok(transferred)
}

#[cfg(unix)]
fn is_local_link_rejection(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::InvalidInput || error.raw_os_error() == Some(libc::ELOOP)
}

#[cfg(not(unix))]
fn is_local_link_rejection(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::InvalidInput
}

/// Публикуем файл только после полного скачивания. При отмене или ошибке
/// исходный файл остаётся на месте и в интерфейсе, и в MCP.
pub async fn get_file(
    context: &TransferContext,
    sftp: &SftpSession,
    remote_path: &str,
    local_path: &Path,
    overwrite: bool,
) -> Result<u64, String> {
    let metadata = sftp
        .metadata(remote_path.to_owned())
        .await
        .map_err(|err| err.to_string())?;
    let total = metadata.size.unwrap_or(0);
    let parent = local_path.parent().ok_or("errors.invalidRemoteFilename")?;
    let (file, temporary) = tempfile::NamedTempFile::new_in(parent)
        .map_err(|err| err.to_string())?
        .into_parts();
    let file = tokio::fs::File::from_std(file);
    let transferred = download_contents(context, sftp, remote_path, file, total).await?;
    commit_download(temporary, local_path, overwrite, context.active())?;
    Ok(transferred)
}

fn commit_download(
    temporary: tempfile::TempPath,
    local_path: &Path,
    overwrite: bool,
    active: bool,
) -> Result<(), String> {
    if !active {
        return Err("Transfer cancelled".to_owned());
    }
    if overwrite {
        temporary.persist(local_path).map_err(|err| err.error.to_string())
    } else {
        temporary.persist_noclobber(local_path).map_err(|err| local_creation_error(err.error))
    }
}

async fn download_contents(
    context: &TransferContext,
    sftp: &SftpSession,
    remote_path: &str,
    mut local: tokio::fs::File,
    total: u64,
) -> Result<u64, String> {
    let mut remote = sftp
        .open(remote_path.to_owned())
        .await
        .map_err(|err| err.to_string())?;

    let mut transferred = 0u64;
    let mut buffer = vec![0u8; CHUNK];
    let mut reporter = ProgressReporter::new(&context.session_id, &context.transfer_id, "download");

    loop {
        if !context.active() {
            return Err("Transfer cancelled".to_owned());
        }
        let read = remote.read(&mut buffer).await.map_err(|err| err.to_string())?;
        if read == 0 {
            break;
        }
        local.write_all(&buffer[..read]).await.map_err(|err| err.to_string())?;
        transferred += read as u64;
        context.report(&mut reporter, remote_path, transferred, total, 0).await;
    }

    // Если сервер не сообщил размер, total равен нулю. Растущие файлы допустимы.
    if transferred < total {
        return Err(crate::i18n::t("sftp.incompleteDownload", &[("path", remote_path)]));
    }
    local.flush().await.map_err(|err| err.to_string())?;
    local.sync_all().await.map_err(|err| err.to_string())?;
    drop(local);

    context
        .report(&mut reporter, remote_path, transferred, total, 0)
        .await;
    Ok(transferred)
}

/// Рекурсивная загрузка каталога или файла.
///
/// Возвращает дерево результатов; при отмене — с `cancelled: true` на корне.
pub async fn upload_recursive(
    context: &TransferContext,
    sftp: &SftpSession,
    local: &Path,
    remote: &str,
    delete_partial_on_cancel: bool,
) -> Result<TransferOutcome, String> {
    let normalized_remote = utils::normalize_remote_path(remote);
    let metadata = tokio::fs::symlink_metadata(local).await.map_err(|err| err.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err(crate::i18n::t("errors.symlinkUploadNotSupported", &[]));
    }

    if metadata.is_dir() {
        if utils::ensure_remote_directory(sftp, &normalized_remote).await? {
            context.record_group_cleanup_path(normalized_remote.clone()).await;
        }

        let mut directory = tokio::fs::read_dir(local).await.map_err(|err| err.to_string())?;
        let mut entries: Vec<PathBuf> = Vec::new();
        while let Some(entry) = directory.next_entry().await.map_err(|err| err.to_string())? {
            entries.push(entry.path());
        }
        entries.sort();

        let mut items: Vec<TransferOutcome> = Vec::with_capacity(entries.len());
        let mut cancelled = false;
        for path in entries {
            if !context.active() {
                cancelled = true;
                break;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| utils::valid_remote_filename(name))
                .ok_or("errors.invalidRemoteFilename")?;
            let child_remote = format!("{normalized_remote}/{name}");
            let child = Box::pin(upload_recursive(
                context,
                sftp,
                &path,
                &child_remote,
                delete_partial_on_cancel,
            ))
            .await?;
            cancelled = child.cancelled == Some(true);
            items.push(child);
            if cancelled {
                break;
            }
        }

        return Ok(TransferOutcome {
            remote_path: normalized_remote,
            is_dir: Some(true),
            cancelled: cancelled.then_some(true),
            items: Some(items),
            ..TransferOutcome::empty()
        });
    }

    let existing_target = match sftp.metadata(normalized_remote.clone()).await {
        Ok(_) => true,
        Err(err) if utils::is_no_such_file(&err) => false,
        Err(err) => return Err(err.to_string()),
    };
    let upload_path = if existing_target {
        utils::temp_remote_path(&normalized_remote, &context.transfer_id)
    } else {
        normalized_remote.clone()
    };
    context.record_group_cleanup_path(upload_path.clone()).await;

    match put_file(context, sftp, &local.to_string_lossy(), &upload_path).await {
        Ok(size) => {
            if existing_target {
                utils::promote_remote_path(sftp, &upload_path, &normalized_remote).await?;
                context.record_group_cleanup_path(normalized_remote.clone()).await;
            }
            Ok(TransferOutcome {
                remote_path: normalized_remote,
                size: Some(size),
                ..TransferOutcome::empty()
            })
        }
        Err(err) if is_cancellation_like(&err, context.active()) => {
            if delete_partial_on_cancel {
                utils::remove_remote_path(sftp, &upload_path).await;
            }
            Ok(TransferOutcome {
                remote_path: normalized_remote,
                cancelled: Some(true),
                ..TransferOutcome::empty()
            })
        }
        Err(err) => Err(err),
    }
}

fn local_creation_error(error: std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::AlreadyExists {
        "gpui.sftpNameExists".into()
    } else {
        error.to_string()
    }
}

/// Рекурсивное скачивание в новую папку внутри временного каталога.
pub async fn download_recursive(
    context: &TransferContext,
    sftp: &SftpSession,
    remote: &str,
    local: &Path,
) -> Result<TransferOutcome, String> {
    download_entry(context, sftp, remote, local, true).await
}

async fn download_entry(
    context: &TransferContext,
    sftp: &SftpSession,
    remote: &str,
    local: &Path,
    root: bool,
) -> Result<TransferOutcome, String> {
    let normalized_remote = utils::normalize_remote_path(remote);
    let metadata = sftp
        .symlink_metadata(normalized_remote.clone())
        .await
        .map_err(|err| err.to_string())?;
    if utils::is_symlink(&metadata) {
        return Err(crate::i18n::t(
            "mcp.symlinkNotSupported",
            &[("path", &normalized_remote)],
        ));
    }

    if root && !utils::is_dir(&metadata) {
        return Err(crate::i18n::t("sftp.directoryChanged", &[("path", &normalized_remote)]));
    }

    if utils::is_dir(&metadata) {
        tokio::fs::create_dir(local).await.map_err(local_creation_error)?;

        let entries = sftp
            .read_dir(normalized_remote.clone())
            .await
            .map_err(|err| err.to_string())?;
        // Как при подсчёте размера и перетаскивании, не обходим вложенные ссылки.
        let mut names: Vec<String> = entries
            .filter(|entry| !utils::is_symlink(&entry.metadata()))
            .map(|entry| utils::remote_utf8(entry.file_name()))
            .collect::<Result<_, _>>()?;
        names.sort();
        for name in &names {
            utils::validate_local_filename(name)?;
        }

        let mut items: Vec<TransferOutcome> = Vec::with_capacity(names.len());
        let mut cancelled = false;
        for name in names {
            if !context.active() {
                cancelled = true;
                break;
            }
            let child_remote = format!("{normalized_remote}/{name}");
            let child_local = local.join(&name);
            let result = Box::pin(download_entry(
                context,
                sftp,
                &child_remote,
                &child_local,
                false,
            ))
            .await;
            let child = match result {
                Ok(outcome) => outcome,
                Err(err) if is_cancellation_like(&err, context.active()) => TransferOutcome {
                    remote_path: child_remote,
                    local_path: Some(child_local.to_string_lossy().to_string()),
                    cancelled: Some(true),
                    ..TransferOutcome::empty()
                },
                Err(err) => return Err(err),
            };
            cancelled = child.cancelled == Some(true);
            items.push(child);
            if cancelled {
                break;
            }
        }

        return Ok(TransferOutcome {
            remote_path: normalized_remote,
            local_path: Some(local.to_string_lossy().to_string()),
            is_dir: Some(true),
            cancelled: cancelled.then_some(true),
            items: Some(items),
            ..TransferOutcome::empty()
        });
    }

    if !matches!(metadata.permissions.unwrap_or(0) & 0o170000, 0 | 0o100000) {
        return Err(crate::i18n::t(
            "mcp.notRegularFile",
            &[("path", &normalized_remote)],
        ));
    }
    let local_path = local
        .to_str()
        .ok_or("errors.invalidRemoteFilename")?
        .to_owned();
    let total = metadata.size.unwrap_or(0);
    // В новой папке Foo и foo могут оказаться одним локальным файлом.
    let file = tokio::fs::File::create_new(local).await.map_err(local_creation_error)?;
    match download_contents(context, sftp, &normalized_remote, file, total).await {
        Ok(size) => Ok(TransferOutcome {
            remote_path: normalized_remote,
            local_path: Some(local_path),
            size: Some(size),
            ..TransferOutcome::empty()
        }),
        Err(err) if is_cancellation_like(&err, context.active()) => Ok(TransferOutcome {
            remote_path: normalized_remote,
            local_path: Some(local_path),
            cancelled: Some(true),
            ..TransferOutcome::empty()
        }),
        Err(err) => Err(err),
    }
}

impl TransferOutcome {
    pub fn empty() -> Self {
        TransferOutcome {
            remote_path: String::new(),
            local_path: None,
            is_dir: None,
            items: None,
            cancelled: None,
            size: None,
        }
    }
}

/// Отмена или «канал закрылся сервером» — обе ситуации не считаются ошибкой.
///
/// Сервер может закрыть канал при разрыве связи; Electron-версия так же
/// трактовала `Channel closed` / `destroyed` как отмену, чтобы не показывать
/// пользователю ошибку вместо понятного статуса.
fn is_cancellation_like(error: &str, active: bool) -> bool {
    if !active {
        return true;
    }
    error.contains("Transfer cancelled")
        || error.contains("No response from server")
        || error.contains("Channel closed")
        || error.contains("destroyed")
}

/// Вкладка, диалог подтверждения и передача удерживают одну временную копию.
pub struct WatchedFile {
    pub local: PathBuf,
    pub remote: String,
    pub cancel: tokio::sync::watch::Sender<bool>,
    changed: Arc<AtomicBool>,
    _directory: tempfile::TempDir,
}

impl WatchedFile {
    pub fn take_change(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }

    pub fn queue_change(&self) {
        self.changed.store(true, Ordering::Release);
    }
}

impl Drop for WatchedFile {
    fn drop(&mut self) {
        self.cancel.send_replace(true);
    }
}

pub async fn download_and_watch(
    context: &TransferContext,
    sftp: &SftpSession,
    remote_path: &str,
    filename: &str,
) -> Result<WatchedFile, String> {
    let filename = utils::validate_local_filename(filename)?;
    let metadata = sftp.metadata(remote_path.to_owned()).await.map_err(|err| err.to_string())?;
    if !matches!(metadata.permissions.unwrap_or(0) & 0o170000, 0 | 0o100000) {
        return Err("sftp.regularFileOnly".into());
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix("yash_");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir().map_err(|err| err.to_string())?;
    let local_path = dir.path().join(filename);

    let total = metadata.size.unwrap_or(0);
    let file = tokio::fs::File::create_new(&local_path).await.map_err(local_creation_error)?;
    download_contents(context, sftp, remote_path, file, total).await?;

    let changed = Arc::new(AtomicBool::new(false));
    Ok(WatchedFile {
        cancel: spawn_file_watch(local_path.clone(), changed.clone()),
        local: local_path,
        remote: remote_path.to_owned(),
        changed,
        _directory: dir,
    })
}

/// Следит за локальным файлом и сообщает об изменениях с дебаунсом 500 мс.
///
/// Наблюдение сделано опросом метаданных (размер + время изменения) раз в
/// 500 мс, а не подпиской на события ФС: это единственный вариант без
/// платформенных зависимостей, а потеря события здесь не ломает сценарий —
/// следующая загрузка всё равно увидит актуальное содержимое. Период совпадает
/// с дебаунсом `fs.watch` в Electron-версии, поэтому нагрузка на UI и задержка
/// уведомления остаются прежними.
fn spawn_file_watch(
    local_path: PathBuf,
    changed: Arc<AtomicBool>,
) -> tokio::sync::watch::Sender<bool> {
    let (cancellation, mut cancelled) = tokio::sync::watch::channel(false);
    // Снимок нужен до запуска редактора, иначе первая быстрая правка потеряется.
    let mut previous = file_fingerprint(&local_path);
    crate::async_runtime::spawn(async move {
        let mut missing_since = None;

        loop {
            if wait_for_watch_interval(&mut cancelled).await {
                break;
            }

            // Некоторые редакторы при сохранении удаляют и создают файл заново.
            // Даём ему появиться, но завершаем watcher, если файл долго удалён.
            let Some(current) = file_fingerprint(&local_path) else {
                let since = missing_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= WATCH_MISSING_GRACE {
                    break;
                }
                continue;
            };
            missing_since = None;
            if Some(current) == previous {
                continue;
            }
            // Второй опрос подряд: отсекает «изменение» в момент сохранения
            // (редактор часто пишет файл в два прохода).
            if wait_for_watch_interval(&mut cancelled).await {
                break;
            }
            let Some(stable) = file_fingerprint(&local_path) else { continue };
            if stable != current {
                continue;
            }
            previous = Some(stable);
            changed.store(true, Ordering::Release);
        }
        // Редактор может закрыться сразу после сохранения, до второго опроса.
        if let Some(last) = file_fingerprint(&local_path)
            && Some(last) != previous
        {
            changed.store(true, Ordering::Release);
        }
    });
    cancellation
}

async fn wait_for_watch_interval(cancelled: &mut tokio::sync::watch::Receiver<bool>) -> bool {
    tokio::select! {
        result = cancelled.changed() => result.is_err() || *cancelled.borrow(),
        _ = tokio::time::sleep(WATCH_INTERVAL) => false,
    }
}

/// Период опроса файла (совпадает с дебаунсом из Electron-версии).
const WATCH_INTERVAL: Duration = Duration::from_millis(500);
/// Разрешает редактору атомарно заменить временный файл, но ограничивает
/// время жизни watcher-а после закрытия приложения, удалившего этот файл.
const WATCH_MISSING_GRACE: Duration = Duration::from_secs(30);

#[cfg(test)]
#[path = "../tests/sftp_transfer.rs"]
mod tests;

/// Отпечаток файла: размер + время изменения в миллисекундах.
fn file_fingerprint(path: &Path) -> Option<(u64, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    Some((metadata.len(), modified))
}
