//! Агенты запускают отдельные процессы «yassh-client mcp» даже до старта GUI.
//! Ручной сброс позволяет разбудить все мосты текущего профиля одним событием.
//! После закрытия последнего дескриптора Windows удаляет событие.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForSingleObject, INFINITE,
};

fn exit_event() -> std::io::Result<OwnedHandle> {
    let mut profile = DefaultHasher::new();
    crate::paths::config_path().hash(&mut profile);
    let name: Vec<u16> = format!(
        "Local\\com.yash.client.mcp.exit.{:016x}\0",
        profile.finish()
    )
    .encode_utf16()
    .collect();
    // SAFETY: имя заканчивается нулём, дескриптор не наследуется дочерними процессами.
    let event = unsafe { CreateEventW(ptr::null(), 1, 0, name.as_ptr()) };
    if event.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: CreateEventW вернул новый принадлежащий нам дескриптор.
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

pub(crate) fn notify_app_exit() {
    let result = exit_event().and_then(|event| {
        // SAFETY: event жив до завершения вызова.
        if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    });
    if let Err(error) = result {
        crate::logger::warn("MCP", &format!("Failed to notify stdio bridges: {error}"));
    }
}

pub(super) async fn wait_for_app_exit() {
    if let Ok(event) = exit_event() {
        let result = tokio::task::spawn_blocking(move || {
            // SAFETY: поток владеет дескриптором до конца ожидания.
            unsafe { WaitForSingleObject(event.as_raw_handle(), INFINITE) }
        })
        .await;
        if matches!(result, Ok(WAIT_OBJECT_0)) {
            return;
        }
    }
    // При недоступности события остаётся штатное завершение по EOF.
    std::future::pending().await
}
