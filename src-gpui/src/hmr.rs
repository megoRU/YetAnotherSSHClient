//! Адаптация HMR из Бляма (scripts/LICENSE-Blyam) для GPUI 0.3.
mod compatibility;

use dioxus_devtools::{
    DevserverMsg,
    subsecond::{self, HotFn, JumpTable},
};
use futures::StreamExt;
use gpui::{App, Bounds, Context, Window, WindowBounds, point, px, size};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::{runtime::Handle, sync::mpsc};
use tokio_tungstenite::tungstenite::Message;

static RESTART: AtomicBool = AtomicBool::new(false);

const WINDOW_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/target/hmr-window.json");

#[derive(serde::Serialize, serde::Deserialize)]
struct Geometry {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

pub(super) fn load_bounds(cx: &App) -> Option<WindowBounds> {
    let g: Geometry = serde_json::from_slice(&std::fs::read(WINDOW_PATH).ok()?).ok()?;
    let origin = point(px(g.x), px(g.y));
    if g.width < 780.
        || g.height < 520.
        || !cx
            .displays()
            .iter()
            .any(|d| d.bounds().contains(&point(px(g.x + 64.), px(g.y + 20.))))
    {
        return None;
    }
    let bounds = Bounds::new(origin, size(px(g.width), px(g.height)));
    Some(if g.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    })
}

pub(super) fn track_bounds(window: &mut Window, cx: &mut Context<crate::Client>) {
    let mut pending = None;
    cx.observe_window_bounds(window, move |_, window, cx| {
        // Dropping the previous task cancels its timer while the user is dragging.
        let task = cx.spawn_in(window, async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let _ = cx.update(|window, _| save_bounds(window));
        });
        drop(pending.replace(task));
    })
    .detach();
}

fn save_bounds(window: &Window) {
    let state = window.window_bounds();
    let b = state.get_bounds();
    if b.size.width < px(780.) || b.size.height < px(520.) {
        return;
    }
    let geometry = Geometry {
        x: b.origin.x.into(),
        y: b.origin.y.into(),
        width: b.size.width.into(),
        height: b.size.height.into(),
        maximized: matches!(state, WindowBounds::Maximized(_)),
    };
    if let Ok(bytes) = serde_json::to_vec(&geometry) {
        let _ = std::fs::write(WINDOW_PATH, bytes);
    }
}

pub(super) fn restart_requested() -> bool {
    RESTART.load(Ordering::Relaxed)
}

pub(super) fn render<T: 'static, R>(
    content: fn(&mut T, &mut Window, &mut Context<T>) -> R,
    view: &mut T,
    window: &mut Window,
    cx: &mut Context<T>,
) -> R {
    HotFn::current(content).call((view, window, cx))
}

pub(super) fn init(cx: &App, runtime: &Handle) {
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
        while let Some(table) = rx.recv().await {
            cx.update(|cx| apply(table, cx));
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

async fn receive(
    url: String,
    build: u64,
    pid: u32,
    tx: mpsc::Sender<JumpTable>,
) -> gpui::Result<()> {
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
            // dx replaces the desktop process itself on a successful full build.
            DevserverMsg::FullReloadCommand => println!("[hmr] dx full reload"),
            DevserverMsg::Shutdown => break,
            msg => {
                if let Some(table) = targeted(msg, build, pid) {
                    let candidate = match pending.take() {
                        Some(candidate) => candidate,
                        None => compatibility::snapshot()?,
                    };
                    compatibility::check(&sources, &candidate)?;
                    if tx.send(table).await.is_err() {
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
