//! NSIS будит все мосты установленного клиента перед заменой или удалением exe.
//! Имя события должно совпадать с StopMcpBridges в installer/windows.nsi.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

fn install_event() -> std::io::Result<OwnedHandle> {
    let name: Vec<u16> = "Local\\com.yash.client.mcp.install\0"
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

pub(super) async fn wait_for_install() {
    // Установка не затрагивает мосты из каталога разработки.
    if std::env::current_exe().is_ok_and(|exe| exe.with_file_name("uninstall.exe").is_file())
        && let Ok(event) = install_event()
    {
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
