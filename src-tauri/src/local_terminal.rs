//! Локальный терминал — порт `electron/src/local-terminal.ts`.
//!
//! Используется `portable-pty`: на Windows это ConPTY, на Unix — настоящий pty.
//! Вывод читается в отдельном потоке и отправляется в webview каналом рендерера
//! сырыми байтами; завершение процесса — как `local-terminal-exit-${id}` с
//! кодом возврата.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

#[cfg(test)]
use portable_pty::{CommandBuilder, NativePtySystem, PtySize, PtySystem};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex;

pub use crate::local_pty::default_shell;
use crate::local_pty::{self, LocalPty, OpenedPty, ShellProcess};
use crate::logger;

/// Живой локальный терминал: ввод, изменение размеров и убийство процесса.
///
/// Убийтель отделён от `Child`, потому что ожидание завершения процесса живёт
/// в отдельной задаче (код возврата уходит в webview), а закрытие вкладки
/// должно работать и до, и после неё.
pub struct LocalTerminal {
    _process: ShellProcess,
    pty: LocalPty,
}

impl LocalTerminal {
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), String> {
        self.pty.resize(cols, rows)
    }

    pub fn write(&mut self, data: &str) {
        let _ = self.pty.write(data);
    }
}

#[derive(Default)]
pub struct LocalTerminalManager {
    terminals: Mutex<HashMap<String, LocalTerminal>>,
}

impl LocalTerminalManager {
    pub fn new() -> Self {
        LocalTerminalManager::default()
    }

    /// Создаёт PTY и возвращает pid процесса оболочки.
    ///
    /// `output_channel` — канал сырого вывода из рендерера; обязателен, другого
    /// пути доставки вывода нет.
    #[expect(
        clippy::too_many_arguments,
        reason = "Сохраняем существующий интерфейс вызова"
    )]
    pub async fn start(
        &self,
        app: &AppHandle,
        id: &str,
        shell: &str,
        args: &[String],
        cwd: Option<&str>,
        cols: u16,
        rows: u16,
        output_channel: Channel<InvokeResponseBody>,
    ) -> Result<u32, String> {
        self.close(id).await;

        let shell = shell.to_owned();
        let args = args.to_vec();
        let cwd_owned = cwd.map(|value| value.to_owned());
        let OpenedPty {
            pty,
            mut reader,
            mut child,
            process,
        } = tauri::async_runtime::spawn_blocking(move || {
            local_pty::open(&shell, &args, cwd_owned.as_deref(), cols, rows)
        })
        .await
        .map_err(|error| error.to_string())??;
        let pid = child.process_id().unwrap_or(0);
        let id_owned = id.to_owned();

        // Чтение pty: вывод уходит в webview каналом рендерера сырыми байтами.
        let (sender, mut receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        // `blocking_send` допустим: поток не асинхронный.
                        if sender.blocking_send(buffer[..read].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        logger::debug("LocalTerminal", &format!("PTY read finished: {err}"));
                        break;
                    }
                }
            }
        });

        tauri::async_runtime::spawn(async move {
            while let Some(chunk) = receiver.recv().await {
                if chunk.is_empty() {
                    break;
                }
                let _ = output_channel.send(InvokeResponseBody::Raw(chunk));
            }
        });

        // Ожидание завершения процесса: код возврата уходит в webview.
        let app_exit = app.clone();
        let id_exit = id_owned.clone();
        tauri::async_runtime::spawn(async move {
            let exit_code = tauri::async_runtime::spawn_blocking(move || {
                child
                    .wait()
                    .map(|status| status.exit_code() as i32)
                    .unwrap_or(0)
            })
            .await
            .unwrap_or(0);
            let _ = app_exit.emit(&format!("local-terminal-exit-{id_exit}"), exit_code);
        });

        self.terminals.lock().await.insert(
            id_owned,
            LocalTerminal {
                _process: process,
                pty,
            },
        );

        Ok(pid)
    }

    /// Ввод данных в локальный терминал.
    pub async fn input(&self, id: &str, data: &str) {
        if let Some(terminal) = self.terminals.lock().await.get_mut(id) {
            terminal.write(data);
        }
    }

    /// Изменение размеров локального терминала.
    pub async fn resize(&self, id: &str, cols: u16, rows: u16) {
        if let Some(terminal) = self.terminals.lock().await.get_mut(id) {
            if let Err(err) = terminal.resize(cols, rows) {
                logger::warn("LocalTerminal", &format!("Resize failed: {err}"));
            }
        }
    }

    /// Закрытие локального терминала.
    pub async fn close(&self, id: &str) {
        let terminal = self.terminals.lock().await.remove(id);
        if let Some(terminal) = terminal {
            // ConPTY может блокироваться до окончания чтения вывода.
            let _ = tauri::async_runtime::spawn_blocking(move || drop(terminal)).await;
        }
    }

    /// Закрывает все локальные терминалы (выход из приложения).
    pub async fn close_all(&self) {
        let ids: Vec<String> = self.terminals.lock().await.keys().cloned().collect();
        for id in ids {
            self.close(&id).await;
        }
    }
}

/// Тип общего владения терминалом (используется в хелперах).
pub type SharedTerminal = Arc<LocalTerminal>;

#[cfg(test)]
#[path = "tests/local_terminal.rs"]
mod tests;
