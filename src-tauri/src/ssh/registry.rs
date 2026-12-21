//! Реестр SSH-сессий — порт `electron/src/ssh-manager.ts` + `ssh-auth.ts`.
//!
//! Каждой вкладке терминала соответствует запись в реестре: соединение,
//! половина канала для ввода и накопление вывода. Состояние попыток ввода
//! учётных данных живёт отдельно и удаляется при успешном подключении —
//! ровно как `clearAuthState` в Electron-версии.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use russh::ChannelWriteHalf;
use serde::{Deserialize, Serialize};
use tauri::async_runtime::JoinHandle;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Mutex};

use crate::config::SshConfig;
use crate::logger;
use crate::ssh::auth::{is_login_required, SessionAuth};
use crate::ssh::fingerprint::FingerprintGate;
use crate::ssh::session::{self, ConnectOutcome, Connection, SecretPrompt, SharedHandle};

/// Сколько раз подряд пользователь может вводить данные авторизации для
/// одного подключения (совпадает с `MAX_AUTH_ATTEMPTS`).
pub const MAX_AUTH_ATTEMPTS: u16 = 3;

/// Порция вывода, при которой событие отправляется немедленно.
const MAX_OUTPUT_BATCH_BYTES: usize = 64 * 1024;
const OUTPUT_BATCH_DELAY: Duration = Duration::from_millis(4);

#[derive(Serialize)]
struct RootDisk {
    used: u64,
    total: u64,
    percent: u32,
}

fn parse_root_disk(line: &str) -> Option<RootDisk> {
    let mut fields = line.split_whitespace();
    Some(RootDisk {
        used: fields.next()?.parse().ok()?,
        total: fields.next()?.parse().ok()?,
        percent: fields.next()?.strip_suffix('%')?.parse().ok()?,
    })
}

#[derive(Serialize)]
pub struct MonitorSample {
    total: u64,
    idle: u64,
    ram: u64,
    available: u64,
    rx: u64,
    tx: u64,
    uptime: u64,
    disk: Option<RootDisk>,
}

impl MonitorSample {
    /// Счётчики Linux снимаются одним запросом вне интерактивного PTY.
    pub(crate) async fn collect(connection: &Connection) -> Option<Self> {
        const COMMAND: &str = r#"LC_ALL=C awk '
            $1 == "cpu" {
                for (i = 2; i <= 9; i++) total += $i
                idle = $5 + $6
            }
            $1 == "MemTotal:" { ram = $2 }
            $1 == "MemAvailable:" { available = $2 }
            FILENAME == "/proc/uptime" { uptime = $1 }
            FILENAME == "/proc/net/dev" && $1 ~ /:$/ && $1 != "lo:" { rx += $2; tx += $10 }
            END {
                if (!total || !ram || available == "" || !uptime) exit 1
                printf "YASSH %.0f %.0f %.0f %.0f %.0f %.0f %.0f\n", total, idle, ram, available, rx, tx, uptime * 1000
            }
        ' /proc/stat /proc/meminfo /proc/uptime /proc/net/dev && LC_ALL=C df -Pk / | awk '
            $NF == "/" && $(NF-1) ~ /^[0-9]+%$/ { print "disk", $(NF-3), $(NF-4), $(NF-1) }
        '"#;
        let result = session::exec_with_timeout(connection, COMMAND, Duration::from_secs(8)).await.ok()?;
        let mut lines = result.stdout.rsplit_once("YASSH ")?.1.lines();
        let mut values = lines.next()?.split_whitespace();
        let disk = lines.find_map(|line| parse_root_disk(line.strip_prefix("disk ")?));
        Some(Self {
            total: values.next()?.parse().ok()?,
            idle: values.next()?.parse().ok()?,
            ram: values.next()?.parse().ok()?,
            available: values.next()?.parse().ok()?,
            rx: values.next()?.parse().ok()?,
            tx: values.next()?.parse().ok()?,
            uptime: values.next()?.parse().ok()?,
            disk,
        })
    }
}

/// Состояние попыток ввода учётных данных для сессии.
#[derive(Clone)]
pub struct AuthState {
    pub config: SshConfig,
    pub cols: u16,
    pub rows: u16,
    pub attempt: u16,
    pub session: SessionAuth,
    /// Соединение, оставленное открытым в ожидании ответа (keyboard-interactive).
    pub connection: Option<Connection>,
    pub prompt: Option<SecretPrompt>,
}

pub struct TerminalSession {
    pub config: SshConfig,
    pub connection: Connection,
    write_half: Option<Arc<Mutex<ChannelWriteHalf<russh::client::Msg>>>>,
    forwards: HashMap<String, ForwardServer>,
}

#[derive(Default)]
pub struct SessionRegistry {
    terminals: Mutex<HashMap<String, TerminalSession>>,
    auth_states: Mutex<HashMap<String, AuthState>>,
    /// Соединения, созданные для перенаправления портов (в т.ч. для SFTP/MCP).
    helpers: Mutex<HashMap<String, Connection>>,
    /// Каналы вывода терминалов, созданные рендерером.
    ///
    /// Вывод идёт сырыми байтами (`ArrayBuffer`) без base64 и сериализации
    /// событий: другого пути доставки вывода нет. Канал живёт до закрытия
    /// вкладки — повторное подключение с тем же `id` (ввод пароля,
    /// подтверждение отпечатка) использует его же.
    output_channels: Mutex<HashMap<String, Channel<InvokeResponseBody>>>,
    /// Ожидания подтверждения отпечатка ключа хоста.
    ///
    /// Общий шлюз: тем же пользуются SFTP и проброс портов, поэтому у них нет
    /// своего состояния и своей копии правил подтверждения.
    pub fingerprints: FingerprintGate,
}

impl SessionRegistry {
    pub fn new() -> Self {
        SessionRegistry {
            fingerprints: FingerprintGate::new(),
            ..SessionRegistry::default()
        }
    }

    // ── Терминальные сессии ──────────────────────────────────────────────────

    /// Открывает сессию терминала: TCP, авторизация, PTY, shell.
    ///
    /// `attempt` — число уже выданных запросов авторизации (0 для первого
    /// подключения); `session` — данные, введённые в этой вкладке.
    ///
    /// Рекурсия по отпечатку ключа хоста (подтверждение → повторное подключение)
    /// требует явного `Box`: без него future не помещается в свой же размер.
    #[allow(clippy::manual_async_fn)]
    #[expect(clippy::too_many_arguments, reason = "Сохраняем существующий интерфейс вызова")]
    pub fn connect<'a>(
        &'a self,
        app: &'a AppHandle,
        id: &'a str,
        config: SshConfig,
        cols: u16,
        rows: u16,
        session: SessionAuth,
        attempt: u16,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(self.connect_inner(app, id, config, cols, rows, session, attempt))
    }

    #[expect(clippy::too_many_arguments, reason = "Сохраняем существующий интерфейс вызова")]
    async fn connect_inner(
        &self,
        app: &AppHandle,
        id: &str,
        config: SshConfig,
        cols: u16,
        rows: u16,
        session: SessionAuth,
        attempt: u16,
    ) {
        // Предварительная очистка, если сессия с таким ID уже была.
        self.teardown(id).await;

        if is_login_required(&config) {
            logger::info("SSH", &format!("Login required for {}:{} (ID: {id})", config.host, config.effective_port()));
            emit_status(app, id, SshStatusKind::LoginRequired);
            return;
        }

        {
            let mut states = self.auth_states.lock().await;
            states.insert(
                id.to_owned(),
                AuthState {
                    config: config.clone(),
                    cols,
                    rows,
                    attempt,
                    session: session.clone(),
                    connection: None,
                    prompt: None,
                },
            );
        }

        logger::info("SSH", &format!("Connecting to {}:{} (ID: {id})", config.host, config.effective_port()));

        match session::connect(&config, &session).await {
            Ok(ConnectOutcome::Ready(connection)) => {
                self.on_authenticated(app, id, config, cols, rows, connection).await;
            }
            Ok(ConnectOutcome::NeedsSecret { connection, prompt }) => {
                if !self.can_request_auth(id).await {
                    self.report_auth_exhausted(app, id, connection).await;
                    return;
                }
                self.store_pending(app, id, connection, prompt, true).await;
            }
            Ok(ConnectOutcome::NeedsFingerprint { fingerprint }) => {
                // Рукопожатие прервано, соединения нет: ждём решения пользователя
                // и при согласии подключаемся заново. Решение принимает шлюз —
                // тем же механизмом пользуются SFTP и проброс портов.
                let Some(decision) = self
                    .fingerprints
                    .request(
                        app,
                        id,
                        config.id.as_deref(),
                        fingerprint,
                        config.fingerprint.clone(),
                    )
                    .await
                else {
                    return;
                };

                // Канал разорван ⇒ вкладку закрыли, не дожидаясь ответа.
                match decision.await {
                    // Шлюз уже сохранил отпечаток и вернул его: продолжаем
                    // подключение именно с ним.
                    Ok(crate::ssh::FingerprintOutcome::Accept { fingerprint, .. }) => {
                        let mut next = config.clone();
                        next.fingerprint = Some(fingerprint);
                        self.auth_states.lock().await.remove(id);
                        self.teardown(id).await;
                        self.connect(app, id, next, cols, rows, session, attempt).await;
                    }
                    // Отказ: вкладка закрывается, сохранённый отпечаток не
                    // меняется. Статус не отправляем — закрытие идёт из UI.
                    Ok(crate::ssh::FingerprintOutcome::Reject) | Err(_) => {
                        self.auth_states.lock().await.remove(id);
                        self.teardown(id).await;
                    }
                }
            }
            Err(err) => {
                let failure = auth_failure_of(&err);
                // Право на повторный запрос проверяется **до** удаления
                // состояния: `can_request_auth` читает `auth_states`, и после
                // `remove` записи там уже нет, поэтому проверка всегда давала
                // `false`. В итоге первый же отказ авторизации уходил в
                // `emit_error` с «неверный логин или пароль», и форма ввода
                // пароля не появлялась вовсе — сервер так и не спросил пароль.
                let may_retry = failure && self.can_request_auth(id).await;
                self.auth_states.lock().await.remove(id);

                if may_retry {
                    self.teardown(id).await;
                    self.begin_attempt(id, &config, cols, rows, attempt).await;
                    self.request_challenge(app, id, "password", None, None, true);
                    return;
                }
                emit_error(app, id, auth_error_kind(&err), &format_ssh_error(&err));
                self.cleanup_connection(id).await;
            }
        }
    }

    /// Регистрирует канал сырого вывода сессии.
    ///
    /// Канал передаётся рендерером при каждом подключении и обязателен: без
    /// него `on_authenticated` закрывает сессию с локализованной ошибкой.
    pub async fn set_output_channel(&self, id: &str, channel: Channel<InvokeResponseBody>) {
        if id.is_empty() || id.len() > 256 {
            return;
        }
        self.output_channels.lock().await.insert(id.to_owned(), channel);
    }

    async fn on_authenticated(
        &self,
        app: &AppHandle,
        id: &str,
        config: SshConfig,
        cols: u16,
        rows: u16,
        connection: Connection,
    ) {
        self.auth_states.lock().await.remove(id);

        let session = TerminalSession {
            config: config.clone(),
            connection,
            write_half: None,
            forwards: HashMap::new(),
        };

        let channel = match session::open_session_channel(&session.connection).await {
            Ok(channel) => channel,
            Err(err) => {
                emit_error(app, id, auth_error_kind(&err), &format_ssh_error(&err));
                session.connection.disconnect("failed to open shell channel").await;
                return;
            }
        };

        if let Err(err) = channel
            .request_pty(true, "xterm-256color", u32::from(cols), u32::from(rows), 0, 0, &[])
            .await
        {
            let error = err.into();
            emit_error(app, id, auth_error_kind(&error), &format_ssh_error(&error));
            session.connection.disconnect("failed to request pty").await;
            return;
        }
        if let Err(err) = channel.request_shell(true).await {
            let error = err.into();
            emit_error(app, id, auth_error_kind(&error), &format_ssh_error(&error));
            session.connection.disconnect("failed to request shell").await;
            return;
        }

        // Канал регистрируется в `ssh_connect` до подключения; сюда попасть
        // без него можно только при вызове команды из внешнего кода.
        let Some(output_channel) = self.output_channels.lock().await.get(id).cloned() else {
            logger::error("SSH", &format!("SSH output channel missing for ID {id}"));
            emit_error(app, id, SshErrorKind::SshError, &crate::i18n::t("terminal.outputChannelMissing", &[]));
            session.connection.disconnect("output channel missing").await;
            return;
        };

        let (read_half, write_half) = channel.split();
        let mut session = session;
        session.write_half = Some(Arc::new(Mutex::new(write_half)));
        // Channel setup can wait on the server. Only store the ready session
        // under the global registry lock, then disconnect a replaced session
        // after releasing it.
        let replaced = self.terminals.lock().await.insert(id.to_owned(), session);
        if let Some(replaced) = replaced {
            replaced.connection.disconnect("session replaced").await;
        }

        // Рендерер запрашивает ОС сразу после Connected: к этому моменту
        // сессия должна быть зарегистрирована, иначе os_info пропустит запрос.
        emit_status(app, id, SshStatusKind::Connected);

        spawn_reader(app.clone(), id.to_owned(), read_half, output_channel);

        // «Команды при подключении» уходят в канал оболочки, а не выводятся
        // в терминал: иначе текст появлялся в webview, но сервер его не
        // получал и ничего не выполнял (в Electron было `stream.write(cmd + '\n')`).
        self.send_initial_commands(id, config.initial_commands.as_deref()).await;
    }

    /// Отправляет «команды при подключении» в канал оболочки.
    ///
    /// Пустые строки пропускаются, каждая команда завершается переводом
    /// строки. Задержка перед отправкой повторяет поведение Electron-версии:
    /// оболочка успевает вывести приветствие, и введённые команды не
    /// перемешиваются с баннером.
    async fn send_initial_commands(&self, id: &str, commands: Option<&str>) {
        let Some(commands) = commands else { return };
        let list: Vec<&str> = commands.lines().filter(|line| !line.trim().is_empty()).collect();
        if list.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        for command in list {
            self.input(id, &format!("{command}\n")).await;
        }
    }

    /// Обрабатывает ответ рендерера на запрос авторизации.
    pub async fn auth_response(&self, app: &AppHandle, payload: AuthResponse) {
        let id = payload.id.clone();
        if id.is_empty() || id.len() > 256 {
            return;
        }

        let state = self.auth_states.lock().await.get(&id).cloned();
        let Some(state) = state else { return };

        match payload.response {
            ResponseKind::Cancel => {
                logger::info("SSH", &format!("Auth input cancelled for ID: {id}"));
                self.auth_states.lock().await.remove(&id);
                self.teardown(&id).await;
                emit_status(app, &id, SshStatusKind::AuthCancelled);
            }
            ResponseKind::Secret { kind, secret } => {
                if secret.is_empty() {
                    return;
                }
                // Запрос сервера в рамках текущего соединения — отвечаем без
                // переподключения.
                if let (Some(connection), Some(prompt)) = (state.connection.as_ref(), state.prompt.as_ref()) {
                    if matches!(prompt, SecretPrompt::Password { .. }) && kind != "passphrase" {
                        let attempt = state.attempt;
                        match session::resume_with_secret(connection, &state.config, &state.session, prompt, &secret).await
                        {
                            Ok(true) => {
                                let (connection, config, cols, rows) =
                                    (connection.clone(), state.config.clone(), state.cols, state.rows);
                                self.on_authenticated(app, &id, config, cols, rows, connection).await;
                                return;
                            }
                            Ok(false) => {
                                if !self.can_request_auth(&id).await {
                                    self.report_auth_exhausted(app, &id, connection.clone()).await;
                                    return;
                                }
                                self.begin_attempt(&id, &state.config, state.cols, state.rows, attempt).await;
                                self.request_challenge(app, &id, "password", None, None, true);
                                return;
                            }
                            Err(err) => {
                                emit_error(app, &id, auth_error_kind(&err), &format_ssh_error(&err));
                                self.cleanup_connection(&id).await;
                                return;
                            }
                        }
                    }
                }

                let next_session = match kind.as_str() {
                    "passphrase" => SessionAuth { key_passphrase: Some(secret), ..SessionAuth::default() },
                    _ => SessionAuth { password: Some(secret), ..SessionAuth::default() },
                };
                self.auth_states.lock().await.remove(&id);
                self.teardown(&id).await;
                self.connect(app, &id, state.config, state.cols, state.rows, next_session, state.attempt).await;
            }
            ResponseKind::PrivateKey { private_key } => {
                let mut key_config = state.config.clone();
                key_config.auth_type = Some("key".to_owned());
                key_config.private_key = serde_json::to_value(private_key).ok();
                key_config.private_key_path = None;
                key_config.password = None;
                key_config.key_passphrase = None;

                self.auth_states.lock().await.remove(&id);
                self.teardown(&id).await;
                self.connect(app, &id, key_config, state.cols, state.rows, SessionAuth::default(), state.attempt)
                    .await;
            }
        }
    }

    /// Идентификаторы живых интерактивных терминалов сохранённого сервера.
    pub async fn connected_terminal_ids(&self, server_id: &str) -> Vec<String> {
        self.server_connection_status(server_id).await.1
    }

    /// Состояние терминальных соединений и пробросов портов сервера.
    pub async fn server_connection_status(&self, server_id: &str) -> (bool, Vec<String>) {
        let candidates: Vec<_> = self.terminals.lock().await.iter()
            .filter(|(_, session)| session.config.id.as_deref() == Some(server_id))
            .map(|(id, session)| (id.clone(), session.connection.clone(), session.write_half.is_some()))
            .collect();
        let mut ids = Vec::new();
        let mut connected = false;
        for (id, connection, interactive) in candidates {
            if !connection.is_closed_async().await {
                connected = true;
                if interactive { ids.push(id); }
            }
        }
        ids.sort();
        (connected, ids)
    }

    /// Отвечает серверу, запросившему данные в рамках открытого соединения.
    pub async fn input(&self, id: &str, data: &str) {
        let write_half = {
            let terminals = self.terminals.lock().await;
            let Some(session) = terminals.get(id) else { return };
            let Some(write_half) = session.write_half.as_ref() else { return };
            Arc::clone(write_half)
        };
        // Ошибку записи глотать нельзя: она выглядит как «терминал не отвечает»,
        // и найти причину без журнала почти невозможно.
        let result = write_half.lock().await.data_bytes(data.as_bytes().to_vec()).await;
        if let Err(error) = result {
            logger::error("SSH", &format!("Failed to send input for ID {id}: {error}"));
        }
    }

    /// Изменение размеров PTY (`stream.setWindow(rows, cols, 0, 0)`).
    pub async fn resize(&self, id: &str, cols: u16, rows: u16) {
        let write_half = {
            let terminals = self.terminals.lock().await;
            let Some(session) = terminals.get(id) else { return };
            let Some(write_half) = session.write_half.as_ref() else { return };
            Arc::clone(write_half)
        };
        let result = write_half
            .lock()
            .await
            .window_change(u32::from(cols), u32::from(rows), 0, 0)
            .await;
        if let Err(error) = result {
            logger::warn("SSH", &format!("Failed to resize terminal for ID {id}: {error}"));
        }
    }

    pub(crate) async fn monitor_connection(&self, id: &str) -> Option<Connection> {
        Some(self.terminals.lock().await.get(id)?.connection.clone())
    }

    /// Получение информации об ОС сервера (`cat /etc/os-release || uname -a`).
    pub async fn os_info(&self, app: &AppHandle, id: &str) {
        if id.is_empty() || id.len() > 256 {
            return;
        }
        let connection = {
            let terminals = self.terminals.lock().await;
            terminals.get(id).map(|session| session.connection.clone())
        };
        let Some(connection) = connection else { return };

        logger::info("SSH", &format!("Fetching OS info for ID: {id}"));
        match session::exec(&connection, "cat /etc/os-release || uname -a").await {
            Ok(outcome) => {
                logger::info("SSH", &format!("OS info fetched for ID: {id}"));
                let _ = app.emit(&format!("ssh-os-info-{id}"), outcome.stdout);
            }
            Err(err) => logger::error("SSH", &format!("Failed to exec OS info for ID {id}: {err}")),
        }
    }

    /// Закрытие сессии рендерером.
    ///
    /// Ожидание подтверждения отпечатка снимается: иначе закрытая вкладка
    /// оставила бы подключение висеть на несуществующем ответе.
    pub async fn close(&self, id: &str) {
        if id.is_empty() || id.len() > 256 {
            return;
        }
        self.fingerprints.cancel(id).await;
        self.auth_states.lock().await.remove(id);
        self.teardown(id).await;
        self.output_channels.lock().await.remove(id);
    }

    /// Закрывает всё: вызывается при выходе из приложения.
    pub async fn cleanup_all(&self) {
        let ids: Vec<String> = self.terminals.lock().await.keys().cloned().collect();
        for id in ids {
            self.teardown(&id).await;
        }
        self.auth_states.lock().await.clear();
        self.helpers.lock().await.clear();
        self.output_channels.lock().await.clear();
    }

    /// Принимает решение пользователя по отпечатку ключа хоста.
    ///
    /// Общий вход для терминала, SFTP и проброса портов: все они ждут ответа
    /// через один шлюз, поэтому и решение приходит одной командой.
    pub async fn resolve_fingerprint(&self, app: &AppHandle, id: &str, accept: bool) -> bool {
        if id.is_empty() || id.len() > 256 {
            return false;
        }
        self.fingerprints.resolve(app, id, accept).await
    }

    /// Снимает ожидание подтверждения (закрытие вкладки, остановка пересылки).
    pub async fn cancel_fingerprint(&self, id: &str) {
        self.fingerprints.cancel(id).await;
    }

    // ── Перенаправление портов ───────────────────────────────────────────────

    /// Поднимает локальный слушатель и пробрасывает соединения на удалённый адрес.
    #[expect(clippy::too_many_arguments, reason = "Сохраняем существующий интерфейс вызова")]
    pub async fn forward_start(
        &self,
        app: &AppHandle,
        id: &str,
        config: SshConfig,
        local_address: &str,
        local_port: u16,
        remote_address: &str,
        remote_port: u16,
    ) -> Result<bool, String> {
        let connection = self.forward_connect(app, id, &config).await?;
        self.forward_listen(id, &config, &connection, local_address, local_port, remote_address, remote_port)
            .await
    }

    /// Подключается для перенаправления, при необходимости спрашивая отпечаток.
    ///
    /// Отдельный шаг нужен, чтобы подтверждение проходило внутри той же команды:
    /// иначе пересылка стартовала бы только после «нажмите ещё раз».
    async fn forward_connect(
        &self,
        app: &AppHandle,
        id: &str,
        config: &SshConfig,
    ) -> Result<Connection, String> {
        async fn connect_once(config: &SshConfig) -> Result<Connection, ForwardConnectError> {
            match session::connect(config, &SessionAuth::default()).await {
                Ok(ConnectOutcome::Ready(connection)) => Ok(connection),
                Ok(ConnectOutcome::NeedsSecret { .. }) => {
                    Err(ForwardConnectError::Failed(crate::i18n::t("terminal.authFailed", &[])))
                }
                Ok(ConnectOutcome::NeedsFingerprint { fingerprint }) => {
                    Err(ForwardConnectError::NeedsFingerprint(fingerprint))
                }
                Err(error) => Err(ForwardConnectError::Failed(error.localized())),
            }
        }

        match connect_once(config).await {
            Ok(connection) => Ok(connection),
            Err(ForwardConnectError::NeedsFingerprint(fingerprint)) => {
                logger::info("SSH", &format!("Host fingerprint confirmation required for forward {id}"));
                let Some(state) = app.try_state::<crate::state::AppState>() else {
                    return Err(crate::i18n::t("terminal.fingerprintRequired", &[]));
                };
                let Some(decision) = state
                    .terminals
                    .fingerprints
                    .request(
                        app,
                        id,
                        config.id.as_deref(),
                        fingerprint,
                        config.fingerprint.clone(),
                    )
                    .await
                else {
                    return Err(crate::i18n::t("terminal.fingerprintRequired", &[]));
                };

                match decision.await {
                    Ok(crate::ssh::FingerprintOutcome::Accept { fingerprint, .. }) => {
                        // Шлюз вернул подтверждённый отпечаток: продолжаем с ним
                        // и второй раз не спрашиваем.
                        let mut stored = config.clone();
                        stored.fingerprint = Some(fingerprint);
                        match connect_once(&stored).await {
                            Ok(connection) => Ok(connection),
                            Err(error) => Err(error.into_message()),
                        }
                    }
                    Ok(crate::ssh::FingerprintOutcome::Reject) | Err(_) => {
                        Err(crate::i18n::t("terminal.fingerprintRejected", &[]))
                    }
                }
            }
            Err(error) => Err(error.into_message()),
        }
    }

    /// Поднимает слушатель перенаправления на уже открытом соединении.
    #[expect(clippy::too_many_arguments, reason = "Сохраняем существующий интерфейс вызова")]
    pub async fn forward_listen(
        &self,
        id: &str,
        config: &SshConfig,
        connection: &Connection,
        local_address: &str,
        local_port: u16,
        remote_address: &str,
        remote_port: u16,
    ) -> Result<bool, String> {
        let connection = connection.clone();

        let bind: SocketAddr = format!("{local_address}:{local_port}")
            .parse()
            .map_err(|_| format!("Некорректный локальный адрес: {local_address}"))?;

        let forward_id = format!("{local_address}:{local_port}");
        // Повторный запуск на тот же порт: прежний слушатель надо погасить до
        // `bind`, иначе адрес ещё занят.
        if let Some(previous) = self.take_forward(id, &forward_id).await {
            previous.shutdown().await;
        }

        let listener = TcpListener::bind(bind)
            .await
            .map_err(|err| format!("Не удалось занять {local_address}:{local_port}: {err}"))?;

        logger::info(
            "SSH",
            &format!("Local server listening on {local_address}:{local_port} -> {remote_address}:{remote_port} (ID: {id})"),
        );

        let handle = connection.handle.clone();
        let local_address_owned = local_address.to_owned();
        let remote_address_owned = remote_address.to_owned();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

        let task = tauri::async_runtime::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    // `biased`: отмена проверяется первой, чтобы уже принятые
                    // соединения не удерживали слушатель после остановки.
                    biased;
                    _ = &mut stop_rx => break,
                    accepted = listener.accept() => accepted,
                };
                let Ok((mut stream, _peer)) = accepted else { break };
                let handle = handle.clone();
                let local_address = local_address_owned.clone();
                let remote_address = remote_address_owned.clone();
                let local_port = bind.port();

                tauri::async_runtime::spawn(async move {
                    let channel = {
                        let guard = handle.lock().await;
                        guard
                            .channel_open_direct_tcpip(
                                remote_address.as_str(),
                                u32::from(remote_port),
                                local_address.as_str(),
                                u32::from(local_port),
                            )
                            .await
                    };
                    let Ok(channel) = channel else {
                        let _ = stream.shutdown().await;
                        return;
                    };
                    let mut remote = channel.into_stream();
                    match tokio::io::copy_bidirectional(&mut stream, &mut remote).await {
                        Ok(_) => {}
                        Err(err) => logger::debug("SSH", &format!("Port forward ended: {err}")),
                    }
                });
            }
        });

        let mut terminals = self.terminals.lock().await;
        let entry = terminals.entry(id.to_owned()).or_insert_with(|| TerminalSession {
            config: config.clone(),
            connection: connection.clone(),
            write_half: None,
            forwards: HashMap::new(),
        });
        entry.forwards.insert(forward_id, ForwardServer { stop: Some(stop_tx), task });
        drop(terminals);

        self.helpers.lock().await.insert(id.to_owned(), connection);
        Ok(true)
    }

    /// Забирает перенаправление сессии по ключу, чтобы освободить его порт.
    async fn take_forward(&self, id: &str, forward_id: &str) -> Option<ForwardServer> {
        let mut terminals = self.terminals.lock().await;
        terminals.get_mut(id)?.forwards.remove(forward_id)
    }

    /// Останавливает все перенаправления портов сессии.
    ///
    /// Ожидание подтверждения отпечатка снимается: иначе остановка пересылки
    /// во время показа окна оставила бы подключение висеть на несуществующем
    /// ответе.
    pub async fn forward_stop(&self, id: &str) -> bool {
        if id.is_empty() || id.len() > 256 {
            return false;
        }
        self.fingerprints.cancel(id).await;
        logger::info("SSH", &format!("Stopping all port forwards for ID: {id}"));
        // Слушатели гасятся до возврата: пока accept-петля жива, локальный порт
        // остаётся занятым, и немедленный повторный запуск падает с «порт уже
        // занят».
        let forwards: Vec<ForwardServer> = {
            let mut terminals = self.terminals.lock().await;
            match terminals.get_mut(id) {
                Some(session) => session.forwards.drain().map(|(_, forward)| forward).collect(),
                None => Vec::new(),
            }
        };
        for forward in forwards {
            forward.shutdown().await;
        }

        let removed = self.terminals.lock().await.remove(id).is_some();
        let connection = self.helpers.lock().await.remove(id);
        if let Some(connection) = connection {
            connection.disconnect("port forwarding stopped").await;
        }
        if removed {
            self.teardown(id).await;
        }
        true
    }

    // ── Соединения-помощники (SFTP, MCP) ──────────────────────────────────────

    /// Создаёт отдельное соединение для SFTP/MCP: Electron-версия тоже
    /// заводила для них свой `ssh2` клиент, не переиспользуя терминальный.
    pub async fn helper_connection(&self, id: &str, config: &SshConfig) -> Result<Connection, String> {
        if let Some(connection) = self.helpers.lock().await.get(id) {
            if !connection.is_closed() {
                return Ok(connection.clone());
            }
        }

        let outcome = session::connect(config, &SessionAuth::default())
            .await
            .map_err(|err| err.localized())?;
        let connection = match outcome {
            ConnectOutcome::Ready(connection) => connection,
            ConnectOutcome::NeedsSecret { .. } => {
                return Err(crate::i18n::t("terminal.authFailed", &[]));
            }
            // SFTP/MCP не показывают UI подтверждения: сначала сервер нужно
            // подтвердить в терминале, иначе отпечаток просто спросить негде.
            ConnectOutcome::NeedsFingerprint { .. } => {
                return Err(crate::i18n::t("terminal.fingerprintRequired", &[]));
            }
        };
        self.helpers.lock().await.insert(id.to_owned(), connection.clone());
        Ok(connection)
    }

    /// Закрывает соединение-помощник сессии.
    pub async fn drop_helper(&self, id: &str) {
        let connection = self.helpers.lock().await.remove(id);
        if let Some(connection) = connection {
            connection.disconnect("session closed").await;
        }
    }

    // ── Внутреннее ───────────────────────────────────────────────────────────

    async fn can_request_auth(&self, id: &str) -> bool {
        let states = self.auth_states.lock().await;
        states.get(id).map(|state| state.attempt < MAX_AUTH_ATTEMPTS).unwrap_or(false)
    }

    async fn begin_attempt(&self, id: &str, config: &SshConfig, cols: u16, rows: u16, attempt: u16) {
        let mut states = self.auth_states.lock().await;
        states.insert(
            id.to_owned(),
            AuthState {
                config: config.clone(),
                cols,
                rows,
                attempt: attempt + 1,
                session: SessionAuth::default(),
                connection: None,
                prompt: None,
            },
        );
    }

    /// Сохраняет соединение, ожидающее ответа пользователя, и просит ввод.
    async fn store_pending(
        &self,
        app: &AppHandle,
        id: &str,
        connection: Connection,
        prompt: SecretPrompt,
        announce: bool,
    ) {
        let kind = match prompt {
            SecretPrompt::Passphrase => "passphrase",
            SecretPrompt::Password { .. } => "password",
        };
        let (prompt_text, instructions) = match &prompt {
            SecretPrompt::Password { prompts, instructions, .. } => (prompts.first().cloned(), Some(instructions.clone())),
            SecretPrompt::Passphrase => (None, None),
        };

        {
            let mut states = self.auth_states.lock().await;
            if let Some(state) = states.get_mut(id) {
                state.connection = Some(connection);
                state.prompt = Some(prompt);
            }
        }

        if announce {
            let kind = kind.to_owned();
            self.request_challenge(app, id, &kind, prompt_text, instructions, false);
        }
    }

    fn request_challenge(
        &self,
        app: &AppHandle,
        id: &str,
        kind: &str,
        prompt: Option<String>,
        instructions: Option<String>,
        failed: bool,
    ) {
        let attempt = self
            .auth_states
            .try_lock()
            .ok()
            .and_then(|states| states.get(id).map(|state| state.attempt + 1))
            .unwrap_or(1);

        let _ = app.emit(
            &format!("ssh-auth-challenge-{id}"),
            AuthChallenge {
                kind: kind.to_owned(),
                attempt,
                prompt,
                instructions,
                failed: failed.then_some(true),
            },
        );
    }

    /// Исчерпаны попытки ввода: показываем отказ авторизации и закрываем вкладку.
    async fn report_auth_exhausted(&self, app: &AppHandle, id: &str, connection: Connection) {
        self.auth_states.lock().await.remove(id);
        self.teardown(id).await;
        connection.disconnect("auth attempts exhausted").await;
        emit_error(app, id, SshErrorKind::AuthFailure, &crate::i18n::t("terminal.authFailed", &[]));
    }

    /// Закрывает соединение сессии, не трогая состояние авторизации.
    async fn cleanup_connection(&self, id: &str) {
        let session = self.terminals.lock().await.remove(id);
        if let Some(session) = session {
            session.connection.disconnect("connection closed").await;
        }
    }

    /// Полная очистка сессии: перенаправления, соединение, канал, вывод.
    async fn teardown(&self, id: &str) {
        let session = self.terminals.lock().await.remove(id);
        if let Some(session) = session {
            let TerminalSession { connection, write_half, forwards, .. } = session;
            // Перенаправления останавливаются до разрыва соединения: их
            // слушатели держат локальные порты, и без этого порт остаётся занятым
            // после отключения.
            for forward in forwards.into_values() {
                forward.shutdown().await;
            }
            if let Some(write_half) = write_half {
                let write_half = write_half.lock().await;
                let _ = write_half.eof().await;
                let _ = write_half.close().await;
            }
            connection.disconnect("session closed").await;
        }
        self.helpers.lock().await.remove(id);
    }
}

/// Активное перенаправление портов.
///
/// Слушатель живёт в отдельной задаче и держит занятый локальный порт, поэтому
/// перенаправление обязано уметь её остановить: пока accept-петля жива, повторный
/// запуск на том же порту падает с «порт уже занят».
///
/// Отмена сделана через `oneshot`: при отправке (или при drop отправителя, то
/// есть при удалении перенаправления из реестра) accept-петля выходит из цикла и
/// слушатель освобождает порт.
pub struct ForwardServer {
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl ForwardServer {
    /// Останавливает accept-петлю и дожидается её завершения: после этого порт
    /// гарантированно свободен, и перенаправление можно запускать заново.
    async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = self.task.await;
    }
}

// ── События ──────────────────────────────────────────────────────────────────

/// Ошибка подключения для перенаправления портов.
///
/// Отдельный тип нужен, чтобы отличить «нужно спросить отпечаток» от обычного
/// отказа: в первом случае подключение продолжается, во втором — возвращается
/// ошибка пользователю.
enum ForwardConnectError {
    /// Ключ хоста не подтверждён: нужен запрос пользователю.
    NeedsFingerprint(String),
    /// Подключение не удалось.
    Failed(String),
}

impl ForwardConnectError {
    fn into_message(self) -> String {
        match self {
            ForwardConnectError::NeedsFingerprint(_) => crate::i18n::t("terminal.fingerprintRequired", &[]),
            ForwardConnectError::Failed(message) => message,
        }
    }
}

#[derive(Clone, Serialize)]
pub struct AuthChallenge {
    pub kind: String,
    pub attempt: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<bool>,
}

/// Ответ рендерера на запрос авторизации (десериализуется вручную, чтобы
/// строгая проверка `id` осталась в реестре).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthResponse {
    pub id: String,
    #[serde(flatten)]
    pub response: ResponseKind,
}

#[derive(Deserialize)]
#[serde(tag = "response", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ResponseKind {
    Secret { kind: String, secret: String },
    PrivateKey { private_key: crate::config::EncryptedSecret },
    Cancel,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SshStatusKind { Connected, Closed, LoginRequired, AuthCancelled }

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SshErrorKind { AuthFailure, SshError }

#[derive(Clone, Serialize)]
pub struct SshStatusEvent { pub kind: SshStatusKind }

#[derive(Clone, Serialize)]
pub struct SshErrorEvent { pub kind: SshErrorKind, pub message: String }

pub fn emit_status(app: &AppHandle, id: &str, kind: SshStatusKind) {
    let _ = app.emit(&format!("ssh-status-{id}"), SshStatusEvent { kind });
}

pub fn emit_error(app: &AppHandle, id: &str, kind: SshErrorKind, error: &str) {
    logger::error("SSH", &format!("SSH error for ID {id}: {error}"));
    let _ = app.emit(&format!("ssh-error-{id}"), SshErrorEvent { kind, message: error.to_owned() });
}

fn auth_error_kind(err: &session::SshError) -> SshErrorKind {
    if auth_failure_of(err) { SshErrorKind::AuthFailure } else { SshErrorKind::SshError }
}

/// Формирует отображаемый текст; тип ошибки передаётся отдельно в событии.
pub fn format_ssh_error(err: &session::SshError) -> String {
    if auth_failure_of(err) {
        return crate::i18n::t("terminal.authFailed", &[]);
    }
    err.localized()
}

pub fn auth_failure_of(err: &session::SshError) -> bool {
    matches!(err, session::SshError::AuthRejected)
        || err.to_string().contains("authentication")
        || err.to_string().contains("No more authentication")
}

/// Читает канал оболочки и отправляет вывод батчами.
///
/// Батчинг обязателен: сеть отдаёт чанки по несколько сотен байт, а на каждое
/// сообщение webview приходится сериализация и пробуждение IPC. Накопление до
/// 64 КиБ или 4 мс убирает лишние сообщения. Единственная задача отправки
/// сохраняет порядок stdout/stderr и сбрасывает остаток до статуса закрытия.
///
/// Транспорт — канал рендерера (`Channel`): сырые байты без base64 и событий.
fn spawn_reader(
    app: AppHandle,
    id: String,
    mut read_half: russh::ChannelReadHalf,
    output_channel: Channel<InvokeResponseBody>,
) {
    let sink = OutputSink { channel: output_channel };

    tauri::async_runtime::spawn(async move {
        let mut buffer = Vec::with_capacity(MAX_OUTPUT_BATCH_BYTES);
        let flush_delay = tokio::time::sleep(OUTPUT_BATCH_DELAY);
        tokio::pin!(flush_delay);

        loop {
            let msg = tokio::select! {
                _ = &mut flush_delay, if !buffer.is_empty() => {
                    sink.send(std::mem::take(&mut buffer));
                    continue;
                }
                msg = read_half.wait() => msg,
            };
            let chunk = match msg {
                Some(russh::ChannelMsg::Data { data }) | Some(russh::ChannelMsg::ExtendedData { data, .. }) => data,
                Some(russh::ChannelMsg::Eof) | Some(russh::ChannelMsg::Close) | None => break,
                Some(_) => continue,
            };

            if buffer.is_empty() {
                flush_delay.as_mut().reset(tokio::time::Instant::now() + OUTPUT_BATCH_DELAY);
            }
            buffer.extend_from_slice(&chunk);
            if buffer.len() >= MAX_OUTPUT_BATCH_BYTES {
                sink.send(std::mem::take(&mut buffer));
            }
        }

        sink.send(buffer);
        emit_status(&app, &id, SshStatusKind::Closed);
        crate::commands::mark_session_closed(&app, &id);
    });
}

/// Доставка вывода терминала в webview каналом рендерера.
struct OutputSink {
    channel: Channel<InvokeResponseBody>,
}

impl OutputSink {
    /// Отправляет порцию вывода сырыми байтами.
    fn send(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let _ = self.channel.send(InvokeResponseBody::Raw(bytes));
    }
}

/// Открывает вспомогательное соединение для сервисов, которым нужен
/// собственный SSH-клиент (MCP, проброс портов, SFTP отдельной вкладки).
///
/// Соединение не кэшируется: вызывающий код сам управляет его временем жизни.
/// Кэширование живых соединений живёт в [`SessionRegistry::helper_connection`].
pub async fn open_helper_connection(config: &SshConfig) -> Result<Connection, String> {
    match session::connect(config, &SessionAuth::default()).await {
        Ok(ConnectOutcome::Ready(connection)) => Ok(connection),
        Ok(ConnectOutcome::NeedsSecret { .. }) => {
            Err(crate::i18n::t("terminal.authFailed", &[]))
        }
        Ok(ConnectOutcome::NeedsFingerprint { .. }) => Err(crate::i18n::t("terminal.fingerprintRequired", &[])),
        Err(err) => Err(err.localized()),
    }
}

/// Открывает вспомогательное соединение для SFTP/MCP (используется в сервисах).
pub fn connection_of(session: &TerminalSession) -> SharedHandle {
    session.connection.handle.clone()
}

#[cfg(test)]
#[path = "../tests/ssh_registry.rs"]
mod tests;
