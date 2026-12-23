//! Один экземпляр интерфейса на профиль. Команда mcp не занимает блокировку.
use std::{fs::File, io, path::PathBuf, sync::OnceLock, time::Duration};

use gpui::{Context, Window};

static INSTANCE: OnceLock<File> = OnceLock::new();

fn directory() -> io::Result<PathBuf> {
    let dir = dirs::cache_dir()
        .ok_or_else(|| io::Error::other("Missing cache directory"))?
        .join("com.yash.client");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub(super) fn acquire() -> io::Result<bool> {
    let dir = directory()?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("instance.lock"))?;
    match file.try_lock() {
        Ok(()) => {
            INSTANCE
                .set(file)
                .map_err(|_| io::Error::other("Duplicate instance lock"))?;
            Ok(true)
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let _ = File::create_new(dir.join("activate"));
            Ok(false)
        }
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

pub(super) fn watch(window: &mut Window, cx: &mut Context<super::Client>) {
    let Ok(dir) = directory() else { return };
    let request = dir.join("activate");
    cx.spawn_in(window, async move |view, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            if view.upgrade().is_none() {
                break;
            }
            if request.is_file() && std::fs::remove_file(&request).is_ok() {
                let _ = view.update_in(cx, |_, window, cx| {
                    cx.activate(true);
                    window.activate_window();
                });
            }
        }
    })
    .detach();
}

// On Unix we launch the candidate ourselves. Windows NSIS waits for this
// process to exit before starting the new client.
#[cfg(unix)]
pub(super) fn handoff(start: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let Some(lock) = INSTANCE.get() else {
        return start();
    };
    lock.unlock()?;
    let result = start();
    if result.is_err() {
        lock.try_lock().map_err(io::Error::other)?;
    }
    result
}
