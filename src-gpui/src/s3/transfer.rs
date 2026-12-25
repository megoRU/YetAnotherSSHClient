use std::path::{Path, PathBuf};

use tokio::{
    fs::{self, File},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};

use super::{Entry, Kind, Location, Method, Sha256, Storage, local_error, transport_error};
use sha2::Digest;

const CHUNK_SIZE: usize = 128 * 1024;
const MAX_UPLOAD_SIZE: u64 = 5 * 1024 * 1024 * 1024;

pub enum UploadItem {
    File {
        path: PathBuf,
        key: String,
        size: u64,
    },
    EmptyFolder(String),
}

impl UploadItem {
    pub fn key(&self) -> &str {
        match self {
            Self::File { key, .. } | Self::EmptyFolder(key) => key,
        }
    }

    pub fn size(&self) -> u64 {
        match self {
            Self::File { size, .. } => *size,
            Self::EmptyFolder(_) => 0,
        }
    }
}

pub async fn prepare_upload(location: &Location, path: &Path) -> Result<Vec<UploadItem>, String> {
    let key = format!("{}{}", location.prefix, upload_name(path)?);
    upload_items(path, &key).await
}

fn upload_name(path: &Path) -> Result<&str, String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| super::valid_component(name))
        .ok_or_else(|| "errors.invalidRemoteFilename".into())
}

pub fn validate_download_name(name: &str) -> Result<&str, String> {
    crate::sftp::utils::validate_local_filename(name)?;
    #[cfg(windows)]
    {
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            });
        if device
            || name.ends_with(['.', ' '])
            || name.contains(['<', '>', '"', '|', '?', '*'])
            || name.bytes().any(|byte| byte < b' ')
        {
            return Err("errors.invalidRemoteFilename".into());
        }
    }
    Ok(name)
}

pub fn download_relative<'a>(folder: &Entry, object: &'a Entry) -> Result<(&'a str, bool), String> {
    let relative = object
        .key
        .strip_prefix(&folder.key)
        .ok_or("s3.unsupportedKey")?;
    let directory = object.key.ends_with('/');
    if object.kind != Kind::Object || (directory && object.size != 0) {
        return Err("s3.unsupportedKey".into());
    }
    Ok((relative, directory))
}

async fn upload_items(path: &Path, key: &str) -> Result<Vec<UploadItem>, String> {
    let mut pending = vec![(path.to_owned(), key.to_owned())];
    let mut items = Vec::new();
    while let Some((path, key)) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).await.map_err(local_error)?;
        if metadata.is_file() {
            if metadata.len() > MAX_UPLOAD_SIZE {
                return Err("s3.uploadLimit".into());
            }
            items.push(UploadItem::File {
                path,
                key,
                size: metadata.len(),
            });
        } else if metadata.is_dir() {
            let mut children = fs::read_dir(&path).await.map_err(local_error)?;
            let previous = pending.len();
            while let Some(child) = children.next_entry().await.map_err(local_error)? {
                let path = child.path();
                let child_key = format!("{key}/{}", upload_name(&path)?);
                pending.push((path, child_key));
            }
            if pending.len() == previous {
                items.push(UploadItem::EmptyFolder(format!("{key}/")));
            }
        } else {
            return Err("s3.localError".into());
        }
    }
    Ok(items)
}

impl Storage {
    pub async fn upload_path(
        &self,
        location: &Location,
        path: &Path,
        progress: impl Fn(u64, Option<u64>) + Clone + Send + Sync + 'static,
    ) -> Result<(), String> {
        let key = format!("{}{}", location.prefix, upload_name(path)?);
        self.upload_to(&location.bucket, &key, path, false, progress)
            .await
    }

    pub async fn upload_item(
        &self,
        bucket: &str,
        item: &UploadItem,
        overwrite: bool,
        progress: impl Fn(u64) + Clone + Send + Sync + 'static,
    ) -> Result<(), String> {
        match item {
            UploadItem::File { path, key, .. } => {
                self.upload_file(bucket, key, path, overwrite, progress)
                    .await
            }
            UploadItem::EmptyFolder(key) => match self.create_folder(bucket, key).await {
                Err(error) if error == "s3.objectExists" => Ok(()),
                result => result,
            },
        }
    }

    pub(crate) async fn upload_to(
        &self,
        bucket: &str,
        key: &str,
        path: &Path,
        overwrite: bool,
        progress: impl Fn(u64, Option<u64>) + Clone + Send + Sync + 'static,
    ) -> Result<(), String> {
        let items = upload_items(path, key).await?;
        let total = items
            .iter()
            .map(UploadItem::size)
            .fold(0u64, u64::saturating_add);
        progress(0, Some(total));
        let mut sent = 0u64;
        let mut conflict = None;
        for item in items {
            let report = progress.clone();
            match self
                .upload_item(bucket, &item, overwrite, move |bytes| {
                    report(sent.saturating_add(bytes), Some(total));
                })
                .await
            {
                Ok(()) => sent = sent.saturating_add(item.size()),
                Err(error) if error == "s3.objectExists" => conflict = Some(error),
                Err(error) => return Err(error),
            }
        }
        conflict.map_or(Ok(()), Err)
    }

    async fn upload_file(
        &self,
        bucket: &str,
        key: &str,
        path: &Path,
        overwrite: bool,
        progress: impl Fn(u64) + Clone + Send + Sync + 'static,
    ) -> Result<(), String> {
        let mut file = File::open(path).await.map_err(local_error)?;
        let metadata = file.metadata().await.map_err(local_error)?;
        let size = metadata.len();
        if !metadata.is_file() || size > MAX_UPLOAD_SIZE {
            return Err("s3.uploadLimit".into());
        }
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; CHUNK_SIZE];
        let mut source = (&mut file).take(size);
        loop {
            let count = source.read(&mut buffer).await.map_err(local_error)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        file.seek(std::io::SeekFrom::Start(0))
            .await
            .map_err(local_error)?;
        let hash = hex::encode(hasher.finalize());
        let body = futures::stream::try_unfold((file.take(size), 0u64), move |(mut file, sent)| {
            let progress = progress.clone();
            async move {
                let mut chunk = vec![0; CHUNK_SIZE];
                let read = file.read(&mut chunk).await?;
                if read == 0 {
                    return Ok::<_, std::io::Error>(None);
                }
                chunk.truncate(read);
                let sent = sent + read as u64;
                progress(sent);
                Ok(Some((chunk, (file, sent))))
            }
        });
        let response = self
            .object_put(bucket, key, &hash, overwrite)?
            .header("Content-Length", size)
            .body(reqwest::Body::wrap_stream(body))
            .send()
            .await
            .map_err(transport_error)?;
        Self::checked(response).await?;
        Ok(())
    }

    pub async fn download_entry(
        &self,
        location: &Location,
        entry: &Entry,
        path: &Path,
        progress: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<(), String> {
        self.download_to(location, entry, path, true, progress)
            .await
    }

    pub(crate) async fn download_to(
        &self,
        location: &Location,
        entry: &Entry,
        path: &Path,
        overwrite: bool,
        mut progress: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<(), String> {
        validate_download_name(&entry.name)?;
        let parent = path.parent().ok_or("s3.localError")?;
        if entry.kind == Kind::Object {
            let temporary = tempfile::NamedTempFile::new_in(parent).map_err(local_error)?;
            let mut file = File::from_std(temporary.reopen().map_err(local_error)?);
            self.download_file(&location.bucket, &entry.key, &mut file, &mut progress)
                .await?;
            drop(file);
            if overwrite {
                temporary.persist(path).map_err(|_| "s3.localError")?;
            } else {
                temporary.persist_noclobber(path).map_err(|error| {
                    if error.error.kind() == std::io::ErrorKind::AlreadyExists {
                        "s3.downloadExists"
                    } else {
                        "s3.localError"
                    }
                })?;
            }
            return Ok(());
        }
        let folder = download_folder_location(location, entry)?;
        require_absent(path).await?;
        let entries = self.list_entries(&folder, true).await?;
        let total = entries
            .iter()
            .map(|entry| entry.size)
            .fold(0u64, u64::saturating_add);
        progress(0, Some(total));

        // A failed or cancelled transfer drops the entire incomplete tree.
        let temporary = tempfile::tempdir_in(parent).map_err(local_error)?;
        let contents = temporary.path().join("download");
        fs::create_dir(&contents).await.map_err(local_error)?;
        let mut transferred = 0u64;
        for object in entries {
            let (relative, directory) = download_relative(entry, &object)?;
            if relative.is_empty() {
                continue;
            }
            let mut target = contents.clone();
            for component in relative.strip_suffix('/').unwrap_or(relative).split('/') {
                target.push(validate_download_name(component)?);
            }
            if directory {
                fs::create_dir_all(&target).await.map_err(local_error)?;
            } else {
                let parent = target.parent().ok_or("s3.localError")?;
                fs::create_dir_all(parent).await.map_err(local_error)?;
                let mut file = File::create_new(&target).await.map_err(local_error)?;
                let bytes = self
                    .download_file(&location.bucket, &object.key, &mut file, |bytes, _| {
                        progress(transferred.saturating_add(bytes), Some(total));
                    })
                    .await?;
                transferred = transferred.saturating_add(bytes);
            }
        }
        require_absent(path).await?;
        std::fs::rename(contents, path).map_err(local_error)?;
        Ok(())
    }

    pub async fn list_download_folder(
        &self,
        location: &Location,
        entry: &Entry,
    ) -> Result<Vec<Entry>, String> {
        let folder = download_folder_location(location, entry)?;
        self.list_entries(&folder, true).await
    }

    pub async fn open_download(
        &self,
        bucket: &str,
        key: &str,
    ) -> Result<reqwest::Response, String> {
        self.empty_request(Method::GET, bucket, key, &[]).await
    }

    async fn download_file(
        &self,
        bucket: &str,
        key: &str,
        file: &mut File,
        mut progress: impl FnMut(u64, Option<u64>),
    ) -> Result<u64, String> {
        let mut response = self.open_download(bucket, key).await?;
        let total = response.content_length();
        let mut received = 0u64;
        progress(received, total);
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            file.write_all(&chunk).await.map_err(local_error)?;
            received += chunk.len() as u64;
            progress(received, total);
        }
        file.flush().await.map_err(local_error)?;
        Ok(received)
    }
}

fn download_folder_location(location: &Location, entry: &Entry) -> Result<Location, String> {
    if entry.kind != Kind::Folder || !entry.key.ends_with('/') {
        return Err("s3.unsupportedKey".into());
    }
    Ok(Location {
        bucket: location.bucket.clone(),
        prefix: entry.key.clone(),
    })
}

async fn require_absent(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path).await {
        Ok(_) => Err("s3.downloadExists".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(local_error(error)),
    }
}
