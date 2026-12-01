//! Нативная клиентская рамка окна Linux.
//!
//! Окно остаётся декорированным, чтобы GTK штатно рассчитал рамку, тень и
//! области перетаскивания. Системный заголовок при этом скрыт пустым
//! titlebar'ом, а кнопки свернуть/развернуть/закрыть рисует интерфейс
//! приложения (как в Blyam). На X11 пустой titlebar создаётся вручную — без
//! него GTK не включает режим клиентских декораций.

use gtk::prelude::*;
use tauri::WebviewWindow;

pub(super) fn install(window: &WebviewWindow) {
    if let Err(error) = setup_client_frame(window) {
        crate::logger::warn(
            "Window",
            &format!("Failed to set up Linux client frame: {error}"),
        );
    }
}

fn setup_client_frame(window: &WebviewWindow) -> Result<(), Box<dyn std::error::Error>> {
    let gtk_window = window.gtk_window()?;
    let (width, height) = gtk_window.size();
    // Переиспользуем titlebar, если Tao его уже создал, иначе добавляем пустой
    // до показа окна: наличие titlebar'а включает клиентские декорации GTK.
    let titlebar = gtk_window.titlebar().unwrap_or_else(|| {
        let titlebar = gtk::EventBox::new();
        gtk_window.set_titlebar(Some(&titlebar));
        titlebar.upcast()
    });

    titlebar.set_no_show_all(true);
    titlebar.hide();
    // Пустой скрытый titlebar переводит окно в клиентские декорации: GTK сам
    // считает рамку, тень и области перетаскивания, но не рисует заголовок и
    // системные кнопки. Стили декорации не переопределяем — иначе теряется
    // штатный расчёт тени, и по краю остаются следы перерисовки.
    gtk_window.set_decorated(true);
    gtk_window.resize(width, height);
    Ok(())
}
