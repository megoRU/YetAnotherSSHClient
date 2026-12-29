//! Адаптация HMR из Бляма (scripts/LICENSE-Blyam) для GPUI 0.3.
mod compatibility;

use dioxus_devtools::{
    DevserverMsg,
    subsecond::{self, HotFn, JumpTable},
};
use futures::StreamExt;
use gpui::{AnyWindowHandle, App, Context, Window};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::{runtime::Handle, sync::mpsc};
use tokio_tungstenite::tungstenite::Message;

static RESTART: AtomicBool = AtomicBool::new(false);

pub(super) fn restart_requested() -> bool {
    RESTART.load(Ordering::Relaxed)
}

#[cfg(windows)]
pub(super) fn set_window_icon(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ptr::null;
    use windows_sys::Win32::{
        Foundation::HWND,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            WindowsAndMessaging::{
                ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON,
                SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
            },
        },
    };

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as HWND;

    // dx 0.7.12 добавляет значок с ID 32512, а GPUI ищет ресурс с ID 1.
    // SAFETY: HWND получен от живого окна. LR_SHARED оставляет владение
    // загруженными из ресурсов EXE значками у Windows.
    unsafe {
        let module = GetModuleHandleW(null());
        let dpi = GetDpiForWindow(hwnd);
        for (kind, width, height) in [
            (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
            (ICON_BIG, SM_CXICON, SM_CYICON),
        ] {
            let icon = LoadImageW(
                module,
                32512usize as *const u16,
                IMAGE_ICON,
                GetSystemMetricsForDpi(width, dpi),
                GetSystemMetricsForDpi(height, dpi),
                LR_SHARED,
            );
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, kind as usize, icon as isize);
            }
        }
    }
}

pub(super) fn render<T: 'static, R>(
    content: fn(&mut T, &mut Window, &mut Context<T>) -> R,
    view: &mut T,
    window: &mut Window,
    cx: &mut Context<T>,
) -> R {
    HotFn::current(content).call((view, window, cx))
}

enum Event {
    SaveWindow,
    Patch(JumpTable),
}

pub(super) fn init(
    cx: &App,
    runtime: &Handle,
    window: AnyWindowHandle,
    view: gpui::WeakEntity<crate::Client>,
) {
    let save_window = move |cx: &mut App| {
        let _ = window.update(cx, |_, w, cx| {
            let _ = view.update(cx, |this, cx| this.flush_window(w, cx));
        });
    };
    let save_on_quit = save_window.clone();
    cx.on_app_quit(move |cx| {
        save_on_quit(cx);
        std::future::ready(())
    })
    .detach();
    let Some(address) = dioxus_cli_config::devserver_raw_addr() else {
        eprintln!("[hmr] no dx server, hot reload disabled");
        return;
    };
    if !address.ip().is_loopback() {
        eprintln!("[hmr] refusing non-local dx server {address}");
        return;
    }
    let build = dioxus_cli_config::build_id();
    let pid = std::process::id();
    // Subsecond caches this address on first use. Resolve it on the UI thread.
    let anchor = subsecond::aslr_reference();
    let url = format!("ws://{address}/_dioxus?aslr_reference={anchor}&build_id={build}&pid={pid}");
    let (tx, mut rx) = mpsc::channel(16);
    let worker = runtime.spawn(receive(url, build, pid, tx));
    cx.spawn(async move |cx| {
        while let Some(event) = rx.recv().await {
            cx.update(|cx| match event {
                Event::SaveWindow => save_window(cx),
                Event::Patch(table) => apply(table, cx),
            });
            if restart_requested() {
                worker.abort();
                return;
            }
        }
        let reason = match worker.await {
            Ok(Ok(())) => return,
            Ok(Err(error)) => format!("{error:#}"),
            Err(error) => error.to_string(),
        };
        cx.update(|cx| restart(cx, &reason));
    })
    .detach();
}

pub(super) fn restart(cx: &mut App, reason: &str) {
    eprintln!("[hmr] full restart: {reason}");
    RESTART.store(true, Ordering::Relaxed);
    cx.quit();
}

fn apply(table: JumpTable, cx: &mut App) {
    let root = crate::Client::render_content as *const () as u64;
    let Some(offset) = (subsecond::aslr_reference() as u64).checked_sub(table.aslr_reference)
    else {
        return restart(cx, "invalid executable anchor");
    };
    if !table.map.contains_key(&root.wrapping_sub(offset)) {
        return restart(cx, "patch has no Client render entry");
    }
    println!(
        "[hmr] applying {} symbols from {} on {:?}",
        table.map.len(),
        table.lib.display(),
        std::thread::current().id()
    );
    // SAFETY: executable code from our trusted local dx build, filtered for
    // this process. GPUI serializes foreground updates with rendering.
    match unsafe { subsecond::apply_patch(table) } {
        Ok(()) => {
            cx.refresh_windows();
            println!("[hmr] applied");
        }
        Err(error) => restart(cx, &error.to_string()),
    }
}

fn targeted(msg: DevserverMsg, build: u64, pid: u32) -> Option<JumpTable> {
    match msg {
        DevserverMsg::HotReload(msg)
            if msg.for_build_id == Some(build) && msg.for_pid == Some(pid) =>
        {
            msg.jump_table
        }
        _ => None,
    }
}

async fn receive(url: String, build: u64, pid: u32, tx: mpsc::Sender<Event>) -> gpui::Result<()> {
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await?;
    println!("[hmr] connected pid={pid} build={build}");
    let sources = compatibility::snapshot()?;
    let mut pending = None;
    while let Some(frame) = socket.next().await {
        let Message::Text(text) = frame? else {
            continue;
        };
        match serde_json::from_str::<DevserverMsg>(&text)? {
            DevserverMsg::HotPatchStart => pending = Some(compatibility::snapshot()?),
            DevserverMsg::FullReloadFailed => {
                pending = None;
                eprintln!("[hmr] compilation failed, keeping current UI")
            }
            // dx может заменить процесс без вызова on_app_quit.
            DevserverMsg::FullReloadStart | DevserverMsg::FullReloadCommand => {
                if tx.send(Event::SaveWindow).await.is_err() {
                    return Ok(());
                }
            }
            DevserverMsg::Shutdown => break,
            msg => {
                if let Some(table) = targeted(msg, build, pid) {
                    let candidate = match pending.take() {
                        Some(candidate) => candidate,
                        None => compatibility::snapshot()?,
                    };
                    compatibility::check(&sources, &candidate)?;
                    if tx.send(Event::Patch(table)).await.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }
    Err(std::io::Error::other("dx websocket closed").into())
}

// dx 0.7.12 resolves undefined symbols against the EXE. Its x64 jump
// stub overwrites RAX (the size argument of __chkstk), and its absolute
// _tls_index points outside the DLL. Mark both as COFF common so dx
// skips them, then force the strong definitions from the MSVC CRT into
// every image. _alloca_probe is the CRT alias in the __chkstk object.
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
core::arch::global_asm!(
    ".section .drectve,\"yn\"",
    ".ascii \" /include:_tls_used /include:_alloca_probe \"",
    ".comm _tls_index,4,2",
    ".comm __chkstk,1,0",
    ".text",
);
