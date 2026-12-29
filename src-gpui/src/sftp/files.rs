//! Файловые операции SFTP — порт `SftpFileService.ts` и `sftp-operations.ts`.
//!
//! Формат записи `SftpFileEntry` повторяет `ssh2`: `attrs` содержит полный
//! `st_mode` (вместе с битами типа файла), потому что рендерер определяет
//! каталог/файл/симлинк через `mode & 0o170000`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use futures::stream::{self, StreamExt};
use russh_sftp::client::{SftpSession, error::Error, fs::Metadata};
use russh_sftp::protocol::StatusCode;
use serde::Serialize;

use crate::i18n;
use crate::sftp::utils;

/// Атрибуты файла в формате `ssh2` (совпадает с `SftpFileEntry['attrs']`).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct FileAttrs {
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub atime: u32,
    pub mtime: u32,
}

impl From<&russh_sftp::client::fs::Metadata> for FileAttrs {
    fn from(metadata: &russh_sftp::client::fs::Metadata) -> Self {
        FileAttrs {
            mode: metadata.permissions.unwrap_or(0),
            uid: metadata.uid.unwrap_or(0),
            gid: metadata.gid.unwrap_or(0),
            size: metadata.size.unwrap_or(0),
            atime: metadata.atime.unwrap_or(0),
            mtime: metadata.mtime.unwrap_or(0),
        }
    }
}

/// Элемент каталога в формате `SftpFileEntry`.
#[derive(Debug, Clone, Serialize)]
pub struct FileEntry {
    pub filename: String,
    pub longname: String,
    pub attrs: FileAttrs,
    /// Атрибуты цели симлинка (для отображения «ссылка на …»).
    #[serde(rename = "targetAttrs", skip_serializing_if = "Option::is_none")]
    pub target_attrs: Option<FileAttrs>,
}

/// Результат локального `stat` (`FsStatResult`).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct FsStatResult {
    #[serde(rename = "isDir")]
    pub is_dir: bool,
    pub size: u64,
}

fn is_dir_mode(mode: u32) -> bool {
    mode & 0o170_000 == 0o040_000
}

const LINK_CONCURRENCY: usize = 16;

/// MCP группирует записи по собственному типу, браузер — по типу цели ссылки.
pub async fn readdir(sftp: &SftpSession, path: &str) -> Result<Vec<FileEntry>, String> {
    read_entries(sftp, path, false).await
}

pub async fn readdir_for_browser(sftp: &SftpSession, path: &str) -> Result<Vec<FileEntry>, String> {
    read_entries(sftp, path, true).await
}

async fn read_entries(
    sftp: &SftpSession,
    path: &str,
    group_link_targets: bool,
) -> Result<Vec<FileEntry>, String> {
    let entries = match sftp.read_dir(path.to_owned()).await {
        Ok(entries) => entries,
        Err(err) => {
            return Err(i18n::t(
                "errors.readdirError",
                &[("message", &err.to_string())],
            ));
        }
    };

    let mut result = Vec::new();
    let mut links = Vec::new();
    for entry in entries {
        let Ok(filename) = entry.file_name().into_string() else { continue };
        if !utils::valid_remote_filename(&filename) {
            continue;
        }
        let metadata = entry.metadata();
        let attrs = FileAttrs::from(&metadata);

        if utils::is_symlink(&metadata) {
            links.push((result.len(), entry.path()));
        }

        result.push(FileEntry {
            longname: longname(&filename, &metadata),
            filename,
            attrs,
            target_attrs: None,
        });
    }

    let mut targets = stream::iter(links)
        .map(|(index, path)| async move { (index, sftp.metadata(path).await) })
        .buffer_unordered(LINK_CONCURRENCY);
    while let Some((index, metadata)) = targets.next().await {
        result[index].target_attrs = metadata.as_ref().ok().map(FileAttrs::from);
    }

    result.sort_by_cached_key(|entry| {
        let attrs = if group_link_targets {
            entry.target_attrs.unwrap_or(entry.attrs)
        } else {
            entry.attrs
        };
        (!is_dir_mode(attrs.mode), entry.filename.to_lowercase())
    });
    Ok(result)
}

/// Воспроизводит колонку `longname` в формате `ls -l`.
fn longname(filename: &str, metadata: &russh_sftp::client::fs::Metadata) -> String {
    let mode = metadata.permissions.unwrap_or(0);
    let size = metadata.size.unwrap_or(0);
    let uid = metadata.uid.unwrap_or(0);
    let gid = metadata.gid.unwrap_or(0);
    format!("{mode:o} 1 {uid} {gid} {size:>12} {filename}")
}

pub async fn realpath(sftp: &SftpSession, path: &str) -> Result<String, String> {
    utils::remote_utf8(sftp.canonicalize(path).await.map_err(|err| err.to_string())?)
}

pub async fn mkdir(sftp: &SftpSession, path: &str) -> Result<(), String> {
    sftp.create_dir(path.to_owned())
        .await
        .map_err(|err| i18n::t("errors.mkdirError", &[("message", &err.to_string())]))
}

pub async fn rename(sftp: &SftpSession, old_path: &str, new_path: &str) -> Result<(), String> {
    sftp.rename(old_path.to_owned(), new_path.to_owned())
        .await
        .map_err(|err| i18n::t("errors.renameError", &[("message", &err.to_string())]))
}

pub async fn chmod(sftp: &SftpSession, path: &str, mode: u32) -> Result<(), String> {
    // SETSTAT применяет все переданные атрибуты, включая размер.
    let attributes = Metadata {
        permissions: Some(mode & 0o7777),
        ..Metadata::default()
    };
    sftp.set_metadata(path.to_owned(), attributes)
        .await
        .map_err(|err| i18n::t("errors.chmodError", &[("message", &err.to_string())]))
}

/// Удаление файла или каталога (рекурсивно для каталога).
pub async fn remove(sftp: &SftpSession, path: &str, is_dir: bool) -> Result<(), String> {
    let result = if is_dir {
        delete_remote_tree(sftp, path, DELETE_CONCURRENCY).await
    } else {
        sftp.remove_file(path.to_owned()).await.map_err(|err| err.to_string())
    };

    result.map_err(|err| {
        let kind = if is_dir {
            i18n::t("sftp.folder", &[]).to_lowercase()
        } else {
            i18n::t("sftp.file", &[]).to_lowercase()
        };
        i18n::t("errors.deleteError", &[("type", &kind), ("message", &err)])
    })
}

/// Одновременных SFTP-операций при рекурсивном удалении.
const DELETE_CONCURRENCY: usize = 16;

/// Рекурсивное удаление с ограничением числа параллельных операций.
///
/// Каталог удаляется только после всех своих детей, симлинки не разворачиваются.
/// Параллельны только запросы одного уровня. До удаления родительских папок
/// дожидаемся всех ответов для дочерних элементов.
pub async fn delete_remote_tree(
    sftp: &SftpSession,
    root: &str,
    concurrency: usize,
) -> Result<(), String> {
    let levels = collect_tree(sftp, root).await?;
    for paths in levels.into_values().rev() {
        let mut results = stream::iter(paths)
            .map(|(path, is_dir)| async move {
                if is_dir {
                    sftp.remove_dir(path).await
                } else {
                    sftp.remove_file(path).await
                }
            })
            .buffer_unordered(concurrency.max(1));
        while let Some(result) = results.next().await {
            match result {
                Ok(()) => {}
                Err(Error::Status(status)) if status.status_code == StatusCode::NoSuchFile => {}
                Err(err) => return Err(err.to_string()),
            }
        }
    }

    Ok(())
}

type TreeLevels = BTreeMap<usize, Vec<(String, bool)>>;

async fn collect_tree(sftp: &SftpSession, root: &str) -> Result<TreeLevels, String> {
    let mut collected = TreeLevels::new();
    let root = utils::normalize_remote_path(root);
    if root == "/" || root.split('/').any(|part| matches!(part, "." | "..")) {
        return Err(i18n::t("errors.invalidRemoteFilename", &[]));
    }
    // Между показом списка и подтверждением каталог могли заменить ссылкой.
    match sftp.symlink_metadata(root.clone()).await {
        Ok(metadata) if utils::is_dir(&metadata) => {}
        Ok(_) => return Err(i18n::t("sftp.directoryChanged", &[("path", &root)])),
        Err(Error::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
            return Ok(collected);
        }
        Err(err) => return Err(err.to_string()),
    }
    collected
        .entry(depth_of(&root))
        .or_default()
        .push((root.clone(), true));
    let mut directories: Vec<String> = vec![root];

    while let Some(directory) = directories.pop() {
        let entries = match sftp.read_dir(directory).await {
            Ok(entries) => entries,
            Err(Error::Status(status)) if status.status_code == StatusCode::NoSuchFile => continue,
            Err(err) => return Err(err.to_string()),
        };

        for entry in entries {
            let filename = utils::remote_utf8(entry.file_name())?;
            if !utils::valid_remote_filename(&filename) {
                return Err(i18n::t("errors.invalidRemoteFilename", &[]));
            }
            let path = utils::remote_utf8(entry.path())?;
            let is_dir = utils::is_dir(&entry.metadata());
            if is_dir {
                directories.push(path.clone());
            }
            collected
                .entry(depth_of(&path))
                .or_default()
                .push((path, is_dir));
        }
    }

    Ok(collected)
}

fn depth_of(path: &str) -> usize {
    path.bytes().filter(|&ch| ch == b'/').count()
}

/// Локальный `stat` с размером папки (порт `statLocal`).
pub async fn stat_local(file_path: &str) -> Option<FsStatResult> {
    if file_path.is_empty() || file_path.len() > 4096 {
        return None;
    }
    let path = Path::new(file_path);
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) => {
            crate::logger::error("FS", &format!("Error stating file {file_path}: {err}"));
            return None;
        }
    };

    let is_dir = metadata.is_dir();
    let size = if is_dir {
        utils::local_folder_size(path).await
    } else {
        metadata.len()
    };
    Some(FsStatResult { is_dir, size })
}

/// Локальный размер файла (для прогресса прямой загрузки).
pub fn local_file_size(path: &str) -> u64 {
    std::fs::metadata(path).map(|metadata| metadata.len()).unwrap_or(0)
}

/// Удобная обёртка владения SFTP-каналом.
pub type SharedSftp = Arc<SftpSession>;

#[cfg(test)]
#[path = "../tests/sftp_files.rs"]
mod tests;
