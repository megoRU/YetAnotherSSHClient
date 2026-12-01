use gtk::prelude::*;
use tauri::{Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

use super::{WindowBounds, WindowGeometry};

// GTK читается только на главном потоке. На Wayland configure-event и кэш
// геометрии Tao могут не отражать текущую раскладку GtkWindow.
pub(super) async fn read(window: &WebviewWindow) -> Option<WindowGeometry> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let native = window.clone();
    window
        .run_on_main_thread(move || {
            let geometry = native
                .gtk_window()
                .ok()
                .filter(|gtk| gtk.is_mapped())
                .map(|gtk| {
                    let scale = f64::from(gtk.scale_factor());
                    let (width, height) = gtk.size();
                    let wayland = gtk.display().type_().name() == "GdkWaylandDisplay";
                    let position = (!wayland).then(|| {
                        let (x, y) = gtk.position();
                        PhysicalPosition::new(
                            (f64::from(x) * scale).round() as i32,
                            (f64::from(y) * scale).round() as i32,
                        )
                    });
                    WindowGeometry {
                        minimized: gtk.window().is_some_and(|window| {
                            window.state().contains(gtk::gdk::WindowState::ICONIFIED)
                        }),
                        maximized: gtk.is_maximized(),
                        position,
                        size: (width > 0 && height > 0).then(|| {
                            PhysicalSize::new(
                                super::to_physical(f64::from(width), scale),
                                super::to_physical(f64::from(height), scale),
                            )
                        }),
                    }
                });
            let _ = send.send(geometry);
        })
        .ok()?;
    receive.await.ok().flatten()
}

pub(super) async fn restore(window: &WebviewWindow, bounds: &WindowBounds) -> tauri::Result<()> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let native = window.clone();
    let (width, height) = (bounds.width, bounds.height);
    window.run_on_main_thread(move || {
        let result = native.gtk_window().map(|gtk| {
            // Размер в конфиге — физические пиксели, а `GtkWindow` принимает
            // логические. Делим на масштаб самого окна, а не на масштаб
            // монитора из Tauri: на Wayland они расходятся (Tauri может
            // сообщать 1.0, а GDK — 2.0 из-за дробного масштабирования), и
            // тогда окно на каждом запуске сохранялось вдвое больше прежнего,
            // пока буфер Wayland не переставал помещаться во `ftruncate`.
            let scale = f64::from(gtk.scale_factor()).max(1.0);
            let width = (f64::from(width) / scale).round().max(1.0) as i32;
            let height = (f64::from(height) / scale).round().max(1.0) as i32;
            gtk.set_default_size(width, height);
            if !crate::config::load().maximized && !gtk.is_maximized() {
                gtk.resize(width, height);
            }
        });
        let _ = send.send(result);
    })?;
    receive.await.unwrap_or(Ok(()))
}

pub(super) fn attach(window: &WebviewWindow) -> tauri::Result<()> {
    let gtk = window.gtk_window()?;
    let app = window.app_handle().clone();
    let previous = std::cell::Cell::new(None);
    gtk.connect_size_allocate(move |gtk, allocation| {
        if !gtk.is_mapped() {
            return;
        }
        let geometry = (
            allocation.width(),
            allocation.height(),
            gtk.scale_factor(),
            gtk.is_maximized(),
        );
        if previous.replace(Some(geometry)) == Some(geometry) {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            super::save_window_state(&app).await;
        });
    });
    Ok(())
}
