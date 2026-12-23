//! Точка входа приложения на Tauri 2.
//!
//! Сборка `tauri::generate_context!()` читает `tauri.conf.json`, а набор
//! команд формируется [`generate_handler`]: имена команд совпадают с каналами
//! Electron, поэтому фронтенд переключается на мост без переписывания.

pub(crate) use tauri::async_runtime;

mod backup_export;
mod backup_restore;
pub mod commands;
pub mod commands_sftp;
pub mod config;
pub mod error;
pub mod i18n;
pub mod keychain;
pub mod keys;
mod local_pty;
pub mod local_terminal;
pub mod logger;
pub mod mcp;
mod mcp_host;
pub mod mcp_danger;
mod openai_tunnel;
pub mod paths;
pub mod sanitize;
pub mod secrets;
pub mod sftp;
pub mod sftp_drag;
pub mod ssh;
pub mod state;
pub mod telemetry;
pub mod updates;
pub mod vault;
pub mod window;

#[cfg(test)]
mod tests;

use std::time::Duration;

use tauri::Manager;

use crate::state::AppState;

/// Отложенная проверка обновлений (не чаще раза в 6 часов).
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// Пауза перед первой фоновой проверкой: не мешает первому кадру.
const FIRST_UPDATE_CHECK_DELAY: Duration = Duration::from_secs(5);

/// Пауза перед отправкой телеметрии: не мешает первому кадру.
const TELEMETRY_DELAY: Duration = Duration::from_secs(3);

/// Максимум времени ожидания событий загрузки webview до показа окна.
/// Фронтенд сам ждёт шрифты не более 1,5 секунды, поэтому запасного ожидания
/// в 2 секунды достаточно и для Linux/WebKitGTK.
const RENDERER_READY_FALLBACK_DELAY: Duration = Duration::from_secs(2);

/// Общий предел ожидания при выходе, в том числе при обрыве сети.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// Запуск приложения.
pub fn run() {
    logger::init(env!("CARGO_PKG_VERSION"));

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // Второй экземпляр не запускаем: показываем уже открытое окно.
            focus_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_drag::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .setup(|app| {
            let handle = app.handle().clone();

            // Конфиг читается до создания окна: он задаёт геометрию, тему и
            // синхронный снимок для `getConfigSync()`.
            window::create_main_window(&handle)?;
            window::attach_listeners(&handle);

            if let Some(state) = handle.try_state::<AppState>() {
                let app = handle.clone();
                let mcp_state = state.mcp.clone();
                tauri::async_runtime::spawn(async move {
                    mcp::sync_state(&app, &mcp_state).await;
                    openai_tunnel::initialize(&app).await;
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Конфигурация
            commands::get_config,
            commands::get_config_async,
            commands::save_config,
            commands::renderer_content_ready,
            commands::export_config,
            commands::import_config,
            commands::export_logs,
            commands::log_renderer_msg,
            commands::delete_telemetry,
            // Вольт
            commands::vault_get_status,
            commands::vault_init,
            commands::vault_unlock,
            commands::vault_get_recovery_key,
            commands::vault_get_password,
            commands::vault_get_key_passphrase,
            commands::vault_regenerate_key,
            commands::vault_reset,
            // Система
            commands::platform,
            commands::select_key_file,
            commands::load_private_key_file,
            commands::select_executable_file,
            commands::read_clipboard_text,
            commands::write_clipboard_text,
            commands::encrypt_private_key,
            commands::open_external,
            commands::fs_stat,
            // Окно
            commands::window_is_maximized,
            commands::window_minimize,
            commands::window_maximize,
            commands::window_close,
            commands::window_flash,
            // SSH
            commands::ssh_connect,
            commands::ssh_auth_response,
            commands::ssh_input,
            commands::ssh_resize,
            commands::ssh_get_os_info,
            commands::ssh_monitor,
            commands::ssh_close,
            commands::ssh_clear_fingerprint,
            commands::ssh_fingerprint_response,
            commands::ssh_forward_start,
            commands::ssh_forward_stop,
            // SFTP
            commands_sftp::sftp_connect,
            commands_sftp::sftp_realpath,
            commands_sftp::sftp_readdir,
            commands_sftp::sftp_mkdir,
            commands_sftp::sftp_rm,
            commands_sftp::sftp_rename,
            commands_sftp::sftp_chmod,
            commands_sftp::sftp_extract,
            commands_sftp::sftp_download_file,
            commands_sftp::sftp_download_multiple_files,
            commands_sftp::sftp_download_for_drag,
            commands_sftp::sftp_prepare_drag,
            sftp_drag::sftp_drag_out,
            commands_sftp::sftp_cleanup_drag_files,
            commands_sftp::sftp_upload_files_from_paths,
            commands_sftp::sftp_upload_direct,
            commands_sftp::sftp_cancel_upload,
            commands_sftp::sftp_open_in_editor,
            commands_sftp::sftp_open_with,
            commands_sftp::sftp_select_files,
            // Локальный терминал
            commands::local_terminal_start,
            commands::local_terminal_input,
            commands::local_terminal_resize,
            commands::local_terminal_close,
            // MCP
            commands::mcp_get_status,
            openai_tunnel::get_openai_tunnel,
            openai_tunnel::save_openai_tunnel,
            commands::mcp_get_token,
            commands::mcp_get_logs,
            commands::mcp_set_logs_visible,
            commands::mcp_toggle,
            commands::mcp_regenerate_token,
            commands::mcp_open_server,
            commands::mcp_close_server,
            commands::mcp_confirm_command,
            commands::mcp_cancel_run,
            commands::mcp_terminal_snapshot,
            // Обновления
            commands::check_updates,
            commands::start_update_download,
            commands::install_update,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Tauri application")
        .run(|app, event| match event {
            // Задачи, которые не должны конкурировать с первым рендером.
            tauri::RunEvent::Ready => {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    start_post_show_tasks(handle).await;
                });
            }
            tauri::RunEvent::Exit => shutdown(app),
            _ => {}
        });
}

/// В Exit решение о выходе уже принято. Tauri завершит процесс сразу после
/// возврата из обработчика, поэтому здесь нужно дождаться фоновых задач.
fn shutdown(app: &tauri::AppHandle) {
    #[cfg(windows)]
    mcp::stdio::notify_app_exit();

    let state = app.state::<AppState>();
    tauri::async_runtime::block_on(async {
        let cleanup = async {
            tokio::join!(
                openai_tunnel::shutdown(&state.openai_tunnel),
                mcp::stop(app, &state.mcp, mcp::StopReason::AppExit),
                state.local_terminals.close_all(),
                state.terminals.cleanup_all(),
                state.sftp.close_all(),
            );
        };
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, cleanup).await.is_err() {
            logger::warn("System", "Timed out waiting for session cleanup on exit");
        }
    });
}

/// Задачи, которые не должны конкурировать с первым рендером.
async fn start_post_show_tasks(app: tauri::AppHandle) {
    // Осиротевшие временные каталоги — с задержкой, чтобы не тормозить запуск.
    let updater_app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        paths::cleanup_orphaned_temp_dirs();
    });

    // Телеметрия — с задержкой, как и остальные фоновые задачи.
    //
    // `RunEvent::Ready` приходит, когда окно создано, но рендерер ещё не
    // показался: `renderer_content_ready` приходит заметно позже. Отправка
    // в этот момент строила `reqwest::Client`, который с rustls читает и
    // разбирает системное хранилище корневых сертификатов, — работа на
    // десятки миллисекунд CPU ровно тогда, когда WebView2 грузит и рисует
    // первый кадр. Теперь клиент поднимается после паузы, когда первый
    // кадр уже показан.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(TELEMETRY_DELAY).await;
        telemetry::send().await;
    });

    // Фоновая проверка идёт на всех платформах, включая macOS: приложение
    // распространяется через DMG с GitHub Releases, а не через Mac App Store,
    // поэтому правила App Store на него не распространяются. Раньше проверка
    // на macOS была отключена — ограничение перешло из Electron-версии, где
    // подписанный `.app.tar.gz` не использовался.
    let handle = updater_app.clone();
    tauri::async_runtime::spawn(async move {
        // Первая проверка — через стартовую задержку, дальше раз в
        // `UPDATE_CHECK_INTERVAL`, пока приложение открыто. Раньше тик был
        // один, и приложение, оставленное запущенным на сутки, обновление
        // так и не увидело бы.
        let mut delay = FIRST_UPDATE_CHECK_DELAY;
        loop {
            tokio::time::sleep(delay).await;
            delay = UPDATE_CHECK_INTERVAL;

            let Some(state) = handle.try_state::<AppState>() else { continue };
            // Троттлинг между запусками: приложение, перезапущенное раньше
            // интервала, новую проверку не делает.
            if !updates::should_check(&state.updater, UPDATE_CHECK_INTERVAL) {
                continue;
            }
            updates::set_last_check(&state.updater).await;
            // Фоновой проверке доступен только сохранённый конфиг: рендерер
            // к этому моменту мог ещё не сохранить настройку.
            let _ = updates::check(&handle, &state.updater).await;
        }
    });

    // Страховка: рендерер сообщает о готовности через `renderer-content-ready`,
    // но если он не смог (ошибка загрузки), окно всё равно показывается.
    let fallback_app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(RENDERER_READY_FALLBACK_DELAY).await;
        let Some(state) = fallback_app.try_state::<AppState>() else { return };
        let (renderer_content_ready, page_loaded) = {
            let window = state.window.lock().await;
            (window.renderer_content_ready, window.page_loaded)
        };
        if renderer_content_ready && page_loaded {
            return;
        }
        logger::warn(
            "Window",
            &format!(
                "Startup fallback after {} ms (page loaded: {page_loaded}, renderer ready: {renderer_content_ready})",
                RENDERER_READY_FALLBACK_DELAY.as_millis()
            ),
        );
        {
            let mut window = state.window.lock().await;
            // Если события WebKitGTK не пришли, не оставляем окно скрытым:
            // fallback сам снимает оба гейта готовности.
            window.page_loaded = true;
            window.renderer_content_ready = true;
        }
        // Если `PageLoadEvent::Started` не пришёл, размер ещё не подгоняли.
        window::prepare_startup_size(&fallback_app).await;
        window::show_if_ready(&fallback_app).await;
    });

    // Перенос секретов в системное хранилище — только после показа окна.
    //
    // Работа состоит из чтения системного хранилища (IPC в Credential Manager,
    // Keychain или D-Bus) и, для старых конфигов, `scrypt` плюс расшифровки
    // блобов. И то и другое на пути к первому кадру означало бы пустой
    // терминал на все время вывода ключа.
    //
    // Дальше эта задача не повторяется: после переноса мастер-ключ на старте не
    // нужен вовсе, а `secrets_in_system_store` в конфиге не даёт открыть вольт
    // заново при следующем запуске.
    let secrets_app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(SECRETS_MIGRATION_DELAY).await;
        let mut config = config::load();
        config::initialize_vault(&mut config);
        if config.secrets_in_system_store == Some(true) {
            return;
        }

        config::recover_vault_in_background(&mut config).await;
        commands::emit_vault_status(&secrets_app, &commands::build_vault_status(&config));
    });
}

/// Пауза перед переносом секретов в системное хранилище.
///
/// Первый кадр к этому моменту уже отрисован и показан, поэтому тяжёлая работа
/// не мешает первому впечатлению. Значение совпадает с задержкой телеметрии:
/// обе задачи не должны отнимать CPU у WebView2, пока он грузит и рисует UI.
const SECRETS_MIGRATION_DELAY: Duration = Duration::from_millis(600);

/// Показывает и фокусирует главное окно (второй экземпляр приложения).
fn focus_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(window::MAIN_WINDOW) {
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        let _ = window.show();
        let _ = window.set_focus();
    }
}
