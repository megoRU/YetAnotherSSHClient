//! Встроенный клиент Secure MCP Tunnel для канала main.
//! Контракт: https://github.com/openai/tunnel-client/blob/master/docs/protocol.md

use std::{
    collections::{BTreeMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::Duration,
};

use axum::{
    body::{to_bytes, Bytes},
    http::{HeaderMap, HeaderValue, StatusCode},
};
use futures::{stream::FuturesUnordered, StreamExt};
use reqwest::{Client, Method, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State};
use tokio::{
    sync::{mpsc, oneshot, Mutex},
    time::{self, Instant},
};

use crate::{
    error::{AppError, AppResult},
    keychain::{self, Slot},
    mcp::{self, McpState},
    state::AppState,
};

#[cfg(test)]
#[path = "tests/openai_tunnel.rs"]
mod tests;

const API: &str = "https://api.openai.com/v1/tunnels";
const WORKERS: usize = 8;
const MAX_LOG_ENTRIES: usize = 100;
const MAX_POLL_BYTES: usize = 16 * 1024 * 1024;
const SHARD: &str = "x-tunnel-shard-token";
const DISABLED: &str = "disabled";
const WAITING: &str = "waiting";
const CONNECTING: &str = "connecting";
const CONNECTED: &str = "connected";
const RETRYING: &str = "retrying";
const FAILED: &str = "failed";
const STORE_ERROR: &str = "openAiTunnel.storageError";

#[derive(Default, Deserialize, PartialEq, Serialize)]
struct Profile {
    tunnel_id: String,
    api_key: String,
    #[serde(default, alias = "enabled")]
    auto_start: bool,
}

#[derive(Default)]
struct Settings {
    profile: Option<Profile>,
    worker: Option<Worker>,
}

struct Worker {
    stop: oneshot::Sender<()>,
    task: tauri::async_runtime::JoinHandle<()>,
}

impl Settings {
    async fn stop_worker(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.stop.send(());
            let _ = worker.task.await;
        }
    }
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct LogEntry {
    event: &'static str,
    http_status: Option<u16>,
    timestamp: i64,
    detail: Option<String>,
}

#[derive(Default)]
struct Activity {
    phase: Option<&'static str>,
    log: VecDeque<LogEntry>,
}

#[derive(Default)]
pub(crate) struct TunnelState {
    settings: Mutex<Settings>,
    activity: Mutex<Activity>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TunnelStatus {
    tunnel_id: String,
    has_key: bool,
    enabled: bool,
    auto_start: bool,
    phase: &'static str,
    log: Vec<LogEntry>,
}

async fn load_profile(app: &AppHandle, state: &AppState, settings: &mut Settings) -> AppResult<()> {
    if settings.profile.is_none() {
        let profile = tauri::async_runtime::spawn_blocking(|| {
            keychain::read_slot_checked(&Slot::OpenAiTunnel)
                .map_err(|_| AppError::Key(STORE_ERROR))?
                .map(|value| {
                    serde_json::from_str::<Profile>(&value).map_err(|_| AppError::Key(STORE_ERROR))
                })
                .transpose()
        })
        .await
        .map_err(|_| AppError::Key(STORE_ERROR))??;
        let profile = profile.unwrap_or_default();
        let auto_start = profile.auto_start;
        settings.profile = Some(profile);
        if auto_start {
            ensure_worker(app, state, settings);
        }
    }
    Ok(())
}

fn valid_tunnel_id(id: &str) -> bool {
    let Some(suffix) = id.strip_prefix("tunnel_") else {
        return false;
    };
    let valid_part = |part: &str, len| {
        part.len() == len
            && part
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    match suffix.split_once('_') {
        Some((namespace, id)) => valid_part(namespace, 4) && valid_part(id, 32),
        None => valid_part(suffix, 32),
    }
}

pub(crate) async fn initialize(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut settings = state.openai_tunnel.settings.lock().await;
    let _ = load_profile(app, &state, &mut settings).await;
}

pub(crate) async fn shutdown(state: &TunnelState) {
    state.settings.lock().await.stop_worker().await;
}

#[tauri::command]
pub(crate) async fn get_openai_tunnel(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<TunnelStatus> {
    let mut settings = state.openai_tunnel.settings.lock().await;
    load_profile(&app, &state, &mut settings).await?;
    Ok(snapshot(&state.openai_tunnel, &settings).await)
}

#[tauri::command]
pub(crate) async fn save_openai_tunnel(
    app: AppHandle,
    state: State<'_, AppState>,
    tunnel_id: String,
    api_key: String,
    enabled: bool,
    auto_start: bool,
    forget_key: bool,
) -> AppResult<TunnelStatus> {
    let mut settings = state.openai_tunnel.settings.lock().await;
    load_profile(&app, &state, &mut settings).await?;
    let enabled = enabled && !forget_key;
    let auto_start = auto_start && !forget_key;
    let tunnel_id = tunnel_id.trim().to_owned();
    let api_key = api_key.trim();
    let previous_key = settings
        .profile
        .as_ref()
        .map_or("", |profile| profile.api_key.as_str());
    let api_key = match (forget_key, api_key.is_empty()) {
        (true, _) => "",
        (false, true) => previous_key,
        (false, false) => api_key,
    };

    if (!tunnel_id.is_empty() || enabled || auto_start) && !valid_tunnel_id(&tunnel_id) {
        return Err(AppError::Key("openAiTunnel.invalidId"));
    }
    if ((enabled || auto_start) && api_key.is_empty())
        || (!api_key.is_empty() && auth_header(api_key).is_none())
    {
        return Err(AppError::Key("openAiTunnel.invalidKey"));
    }
    let profile = Profile {
        tunnel_id,
        api_key: api_key.to_owned(),
        auto_start,
    };
    if settings.profile.as_ref() != Some(&profile) {
        let encoded = serde_json::to_string(&profile).map_err(|_| AppError::Key(STORE_ERROR))?;
        if !tauri::async_runtime::spawn_blocking(move || {
            keychain::write_slot(&Slot::OpenAiTunnel, &encoded)
        })
        .await
        .map_err(|_| AppError::Key(STORE_ERROR))?
        {
            return Err(AppError::Key(STORE_ERROR));
        }
    }

    let credentials_changed = settings
        .profile
        .as_ref()
        .is_none_or(|old| old.tunnel_id != profile.tunnel_id || old.api_key != profile.api_key);
    if !enabled || credentials_changed {
        settings.stop_worker().await;
    }
    settings.profile = Some(profile);
    if enabled {
        ensure_worker(&app, &state, &mut settings);
    }
    Ok(snapshot(&state.openai_tunnel, &settings).await)
}

async fn snapshot(state: &TunnelState, settings: &Settings) -> TunnelStatus {
    let activity = state.activity.lock().await;
    let profile = settings.profile.as_ref();
    let enabled = settings.worker.is_some();
    TunnelStatus {
        tunnel_id: profile.map_or_else(String::new, |profile| profile.tunnel_id.clone()),
        has_key: profile.is_some_and(|profile| !profile.api_key.is_empty()),
        enabled,
        auto_start: profile.is_some_and(|profile| profile.auto_start),
        phase: if enabled {
            activity
                .phase
                .filter(|phase| *phase != DISABLED)
                .unwrap_or(CONNECTING)
        } else {
            DISABLED
        },
        log: activity.log.iter().rev().cloned().collect(),
    }
}

fn auth_header(secret: &str) -> Option<HeaderValue> {
    if secret.is_empty() || !secret.bytes().all(|byte| byte.is_ascii_graphic()) {
        return None;
    }
    let mut header = HeaderValue::from_str(&format!("Bearer {secret}")).ok()?;
    header.set_sensitive(true);
    Some(header)
}

fn ensure_worker(app: &AppHandle, state: &AppState, settings: &mut Settings) {
    let Some(profile) = settings.profile.as_ref() else {
        return;
    };
    if settings.worker.is_some() {
        return;
    }
    let (stop, stopped) = oneshot::channel();
    let app = app.clone();
    let activity = state.openai_tunnel.clone();
    let mcp_state = state.mcp.clone();
    let auth = auth_header(&profile.api_key);
    let tunnel_id = profile.tunnel_id.clone();
    let task = tauri::async_runtime::spawn(async move {
        if let Some(auth) = auth.filter(|_| valid_tunnel_id(&tunnel_id)) {
            supervise(app, mcp_state, activity, auth, tunnel_id, stopped).await;
        } else {
            record(&activity, Some(FAILED), "invalidProfile", None).await;
        }
    });
    settings.worker = Some(Worker { stop, task });
}

async fn record(
    state: &TunnelState,
    phase: Option<&'static str>,
    event: &'static str,
    status: Option<u16>,
) {
    record_detail(state, phase, event, status, None).await;
}

async fn record_detail(
    state: &TunnelState,
    phase: Option<&'static str>,
    event: &'static str,
    status: Option<u16>,
    detail: Option<String>,
) {
    let mut activity = state.activity.lock().await;
    let phase_changed = phase.is_some() && activity.phase != phase;
    if phase == Some(CONNECTED) && !phase_changed {
        return;
    }
    if phase.is_some() {
        activity.phase = phase;
    }
    if !phase_changed
        && activity.log.back().is_some_and(|last| {
            last.event == event && last.http_status == status && last.detail == detail
        })
    {
        return;
    }
    if activity.log.len() == MAX_LOG_ENTRIES {
        activity.log.pop_front();
    }
    activity.log.push_back(LogEntry {
        event,
        http_status: status,
        timestamp: chrono::Utc::now().timestamp_millis(),
        detail,
    });
}

struct Connection {
    app: AppHandle,
    mcp: Arc<McpState>,
    state: Arc<TunnelState>,
    client: Client,
    auth: HeaderValue,
    url: String,
    scope: String,
}

impl Connection {
    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}/{path}", self.url))
            .header("authorization", self.auth.clone())
            .header("x-tunnel-client-name", "yassh")
            .header("x-tunnel-client-version", env!("CARGO_PKG_VERSION"))
            .header("x-tunnel-client-instance-id", &self.scope)
            .header("x-tunnel-client-wire-protocol-version", "2026-08-25")
            .header(
                "x-tunnel-mcp-server-info",
                r#"{"version":2,"channels":[{"name":"main","stateless":true,"proc_affinity":true}]}"#,
            )
    }
}

async fn supervise(
    app: AppHandle,
    mcp: Arc<McpState>,
    state: Arc<TunnelState>,
    auth: HeaderValue,
    tunnel_id: String,
    mut stopped: oneshot::Receiver<()>,
) {
    let Ok(client) = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(25))
        .build()
    else {
        record(&state, Some(FAILED), "clientError", None).await;
        return;
    };
    let mut connection = Connection {
        app,
        mcp,
        state,
        client,
        auth,
        url: format!("{API}/{tunnel_id}"),
        scope: String::new(),
    };
    loop {
        if !mcp::is_running(&connection.mcp).await {
            record(&connection.state, Some(WAITING), WAITING, None).await;
            tokio::select! {
                _ = &mut stopped => break,
                _ = time::sleep(Duration::from_secs(1)) => continue,
            }
        }
        connection.scope = crate::paths::new_uuid();
        record(&connection.state, Some(CONNECTING), CONNECTING, None).await;
        let stop = tokio::select! {
            biased;
            _ = &mut stopped => true,
            _ = wait_for_mcp_stop(&connection.mcp) => false,
            _ = serve(&connection) => false,
        };
        mcp::close_tunnel_sessions(&connection.app, &connection.mcp, &connection.scope, None).await;
        if stop {
            break;
        }
    }
    record(&connection.state, Some(DISABLED), DISABLED, None).await;
}

async fn wait_for_mcp_stop(mcp: &McpState) {
    while mcp::is_running(mcp).await {
        time::sleep(Duration::from_secs(1)).await;
    }
}

type Headers = BTreeMap<String, Vec<String>>;

#[derive(Deserialize)]
struct Command {
    request_id: String,
    shard_token: String,
    #[serde(default)]
    command_type: String,
    channel: Option<String>,
    headers: Option<Headers>,
    jsonrpc: Option<Value>,
    response_timeout: Option<Value>,
}

#[derive(Deserialize)]
struct Envelope {
    commands: Option<Vec<Value>>,
}

async fn serve(connection: &Connection) {
    let (sender, receiver) = mpsc::channel(WORKERS);
    tokio::join!(
        poll(connection, sender),
        handle_commands(connection, receiver),
    );
}

async fn handle_commands(
    connection: &Connection,
    mut receiver: mpsc::Receiver<(Command, Instant)>,
) {
    let mut active = FuturesUnordered::new();
    loop {
        tokio::select! {
            _ = active.next(), if !active.is_empty() => {}
            item = receiver.recv(), if active.len() < WORKERS => match item {
                Some((command, received_at)) => active.push(handle(connection, command, received_at)),
                None => break,
            },
        }
    }
    while active.next().await.is_some() {}
}

async fn poll(connection: &Connection, sender: mpsc::Sender<(Command, Instant)>) {
    let mut shard = None::<HeaderValue>;
    let mut delay = Duration::from_secs(1);
    let path = format!("poll?limit={WORKERS}&timeout_ms=15000");
    loop {
        let mut request = connection.request(Method::GET, &path);
        if let Some(shard) = &shard {
            request = request.header(SHARD, shard.clone());
        }
        let (event, status, retry_after) = match request.send().await {
            Ok(response) => {
                let received_at = Instant::now();
                let status = response.status();
                let hint = shard_hint(response.headers());
                let retry_after = retry_after(response.headers());
                match decode_poll(response).await {
                    Ok(commands) => {
                        if hint.is_some() {
                            shard = hint;
                        }
                        record(&connection.state, Some(CONNECTED), CONNECTED, None).await;
                        delay = Duration::from_secs(1);
                        for item in commands {
                            match serde_json::from_value(item) {
                                Ok(command) => {
                                    if sender.send((command, received_at)).await.is_err() {
                                        return;
                                    }
                                }
                                Err(_) => {
                                    record(&connection.state, None, "invalidCommand", None).await
                                }
                            }
                        }
                        time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                    Err(event) => (event, Some(status.as_u16()), retry_after),
                }
            }
            Err(_) => ("networkError", None, Duration::ZERO),
        };
        // A stale routing hint must not prevent recovery via tokenless polling.
        shard = None;
        record(&connection.state, Some(RETRYING), event, status).await;
        let minimum = if matches!(status, Some(401 | 403 | 404)) {
            Duration::from_secs(30)
        } else {
            delay
        };
        time::sleep(minimum.max(retry_after) + jitter()).await;
        delay = (delay * 2).min(Duration::from_secs(30));
    }
}

fn shard_hint(headers: &HeaderMap) -> Option<HeaderValue> {
    let mut values = headers.get_all(SHARD).iter();
    let value = values.next()?;
    if values.next().is_some() || !valid_shard(value.as_bytes()) {
        return None;
    }
    let mut value = value.clone();
    value.set_sensitive(true);
    Some(value)
}

fn valid_shard(value: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && value
            .iter()
            .all(|byte| byte.is_ascii_graphic() && *byte != b',')
}

fn jitter() -> Duration {
    let mut random = [0];
    let _ = getrandom::fill(&mut random);
    Duration::from_millis(u64::from(random[0]))
}

fn retry_after(headers: &HeaderMap) -> Duration {
    let seconds = headers
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value.parse::<u64>().ok().or_else(|| {
                chrono::DateTime::parse_from_rfc2822(value)
                    .ok()
                    .map(|date| (date.timestamp() - chrono::Utc::now().timestamp()).max(0) as u64)
            })
        });
    Duration::from_secs(seconds.unwrap_or_default().min(120))
}

async fn decode_poll(mut response: reqwest::Response) -> Result<Vec<Value>, &'static str> {
    match response.status() {
        StatusCode::NO_CONTENT => return Ok(Vec::new()),
        StatusCode::OK => {}
        _ => return Err("pollHttpError"),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "networkError")? {
        if body.len() + chunk.len() > MAX_POLL_BYTES {
            return Err("invalidPoll");
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice::<Envelope>(&body)
        .map(|envelope| envelope.commands.unwrap_or_default())
        .map_err(|_| "invalidPoll")
}

fn response_timeout(value: Option<&Value>) -> Option<Duration> {
    let value = value?.as_str()?;
    let split = value.find(|c: char| !c.is_ascii_digit())?;
    let count = value[..split].parse::<u64>().ok()?;
    let nanos = match &value[split..] {
        "ns" => 1,
        "us" => 1_000,
        "ms" => 1_000_000,
        "s" => 1_000_000_000,
        "m" => 60_000_000_000,
        "h" => 3_600_000_000_000,
        _ => return None,
    };
    let duration = count.checked_mul(nanos)?;
    (duration <= i64::MAX as u64).then(|| Duration::from_nanos(duration))
}

fn canonical_channel(channel: Option<&str>) -> Option<String> {
    let channel = channel.unwrap_or_default().trim().to_ascii_lowercase();
    if channel.is_empty() {
        return Some("main".to_owned());
    }
    (channel.len() <= 64
        && channel
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-')))
    .then_some(channel)
}

fn diagnostic_label(value: &str) -> String {
    match value {
        "" => "missing".to_owned(),
        "main"
        | "harpoon"
        | "invalid"
        | "jsonrpc"
        | "session_termination"
        | "oauth_discovery"
        | "http"
        | "http_request"
        | "sse"
        | "mcp_request" => value.to_owned(),
        _ => {
            // Arbitrary discriminator values may contain credentials. Correlate
            // unknown values without writing them verbatim.
            let mut hasher = DefaultHasher::new();
            value.hash(&mut hasher);
            format!("unknown#{:016x}", hasher.finish())
        }
    }
}

async fn handle(connection: &Connection, command: Command, received_at: Instant) {
    if command.request_id.is_empty() || !valid_shard(command.shard_token.as_bytes()) {
        record(&connection.state, None, "invalidCommand", None).await;
        return;
    }
    let channel = canonical_channel(command.channel.as_deref());
    let known_type = matches!(
        command.command_type.as_str(),
        "jsonrpc" | "session_termination" | "oauth_discovery"
    );
    if !known_type || channel.as_deref() != Some("main") {
        let detail = format!(
            "command_type={}, channel={}",
            diagnostic_label(&command.command_type),
            diagnostic_label(channel.as_deref().unwrap_or("invalid")),
        );
        crate::logger::debug("OpenAI Tunnel", &detail);
        let event = match (known_type, channel.as_deref()) {
            (true, Some("harpoon")) => "harpoonUnavailable",
            (true, _) => "unsupportedChannel",
            (false, _) => "unsupportedCommand",
        };
        record_detail(&connection.state, None, event, None, Some(detail)).await;
    }
    let Some(channel) = channel.filter(|_| known_type) else {
        return;
    };
    let deadline = received_at
        + response_timeout(command.response_timeout.as_ref()).unwrap_or(Duration::from_secs(930));
    if deadline <= Instant::now()
        || time::timeout_at(deadline, forward(connection, command, &channel))
            .await
            .is_err()
    {
        record(&connection.state, None, "requestTimeout", None).await;
    }
}

// Keep the handler alive long enough to clean up pending confirmations and
// tool state through the existing cancellation path when the tunnel stops.
struct CancelOnDrop(Arc<Mutex<bool>>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Ok(mut cancelled) = self.0.try_lock() {
            *cancelled = true;
        } else {
            let cancelled = self.0.clone();
            tauri::async_runtime::spawn(async move { *cancelled.lock().await = true });
        }
    }
}

#[derive(Serialize)]
struct Reply<'a> {
    request_id: &'a str,
    channel: &'a str,
    resp_type: &'static str,
    resp_code: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    resp_json: Option<Value>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    resp_headers: Headers,
}

fn tunnel_headers(headers: Option<&Headers>) -> Result<HeaderMap, ()> {
    let mut result = HeaderMap::new();
    for (name, values) in headers.into_iter().flatten() {
        let name = name.to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "mcp-session-id" | "mcp-protocol-version" | "mcp-method" | "mcp-name"
        ) {
            let [value] = values.as_slice() else {
                return Err(());
            };
            if result.contains_key(&name) {
                return Err(());
            }
            let header = axum::http::HeaderName::from_bytes(name.as_bytes()).map_err(|_| ())?;
            result.insert(header, HeaderValue::from_str(value).map_err(|_| ())?);
        }
    }
    Ok(result)
}

impl Reply<'_> {
    fn error(&mut self, status: u16, id: Option<&Value>, code: i32, message: &'static str) {
        self.resp_code = status;
        if let Some(id) = id {
            self.resp_json =
                Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}));
            self.resp_headers.insert(
                "Content-Type".to_owned(),
                vec!["application/json".to_owned()],
            );
        }
    }
}

async fn forward(connection: &Connection, command: Command, channel: &str) {
    if !mcp::is_running(&connection.mcp).await {
        return;
    }
    let rpc_id = command
        .jsonrpc
        .as_ref()
        .and_then(|request| request.get("id"));
    let response_type = match command.command_type.as_str() {
        "session_termination" => "session_termination_response",
        "oauth_discovery" => "oauth_discovery_response",
        _ if rpc_id.is_none() => "notify_ack",
        _ => "jsonrpc_response",
    };
    let mut reply = Reply {
        request_id: &command.request_id,
        channel,
        resp_code: 204,
        resp_type: response_type,
        resp_json: None,
        resp_headers: Headers::new(),
    };
    if channel != "main" {
        reply.error(400, rpc_id, -32603, "Unsupported MCP channel");
        if response_type == "oauth_discovery_response" {
            reply.resp_json = Some(
                json!({"error":{"type":"invalid_request_error","code":"unsupported_channel","message":"Unsupported MCP channel"}}),
            );
            reply.resp_headers.insert(
                "Content-Type".to_owned(),
                vec!["application/json".to_owned()],
            );
        }
        upload(connection, &reply, &command.shard_token).await;
        return;
    }
    let headers = tunnel_headers(command.headers.as_ref());
    match command.command_type.as_str() {
        "session_termination" => {
            if let Some(id) = headers
                .as_ref()
                .ok()
                .and_then(|headers| headers.get("mcp-session-id"))
                .and_then(|id| id.to_str().ok())
                .filter(|id| !id.is_empty())
            {
                mcp::close_tunnel_sessions(
                    &connection.app,
                    &connection.mcp,
                    &connection.scope,
                    Some(id),
                )
                .await;
            } else {
                reply.resp_code = 400;
            }
        }
        "oauth_discovery" => {
            record(&connection.state, None, "oauthUnavailable", None).await;
            reply.resp_code = 404;
            reply.resp_json = Some(
                json!({"error":{"type":"invalid_request_error","code":"oauth_discovery_disabled","message":"OAuth discovery disabled by configuration"}}),
            );
            reply.resp_headers.insert(
                "Content-Type".to_owned(),
                vec!["application/json".to_owned()],
            );
        }
        _ => {
            let Some(request) = command.jsonrpc.as_ref() else {
                record(&connection.state, None, "invalidCommand", None).await;
                return;
            };
            let notification = rpc_id.is_none();
            let Ok(mut headers) = headers else {
                reply.error(400, rpc_id, -32020, "Invalid MCP headers");
                upload(connection, &reply, &command.shard_token).await;
                return;
            };
            // This bridge trusts OpenAI's configured tunnel access policy. The local
            // token is applied only in-process and is never sent to the control plane.
            if let Some(auth) = auth_header(&mcp::token()) {
                headers.insert("authorization", auth);
            }
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            headers.insert(
                "accept",
                HeaderValue::from_static("application/json, text/event-stream"),
            );
            let body = Bytes::from(request.to_string());
            let cancel = CancelOnDrop(Arc::default());
            let handler = mcp::dispatch_tunnel(
                connection.app.clone(),
                connection.mcp.clone(),
                connection.scope.clone(),
                headers,
                body,
                cancel.0.clone(),
            );
            let result = if request.get("method").and_then(Value::as_str) == Some("tools/call")
                && !notification
            {
                tauri::async_runtime::spawn(handler).await.ok()
            } else {
                Some(handler.await)
            };
            if let Some(response) = result {
                let (parts, body) = response.into_parts();
                reply.resp_code = parts.status.as_u16();
                for name in [
                    "Content-Type",
                    "Mcp-Session-Id",
                    "Mcp-Protocol-Version",
                    "Last-Event-ID",
                    "Access-Control-Expose-Headers",
                    "WWW-Authenticate",
                ] {
                    let values: Vec<String> = parts
                        .headers
                        .get_all(name)
                        .iter()
                        .filter_map(|value| value.to_str().ok().map(str::to_owned))
                        .collect();
                    if !values.is_empty() {
                        reply.resp_headers.insert(name.to_owned(), values);
                    }
                }
                if !notification {
                    reply.resp_json = to_bytes(body, MAX_POLL_BYTES)
                        .await
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                        .filter(|value| {
                            value.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
                        });
                }
            } else {
                reply.resp_code = 502;
            }
            if !notification && reply.resp_json.is_none() {
                reply.error(reply.resp_code, rpc_id, -32603, "MCP request failed");
            }
            if reply.resp_code >= 400 {
                record(&connection.state, None, "mcpError", Some(reply.resp_code)).await;
            }
        }
    }
    upload(connection, &reply, &command.shard_token).await;
}

async fn upload(connection: &Connection, reply: &Reply<'_>, shard: &str) {
    let Ok(mut shard) = HeaderValue::from_str(shard) else {
        return;
    };
    shard.set_sensitive(true);
    for attempt in 0..3 {
        let result = connection
            .request(Method::POST, "response")
            .header(SHARD, shard.clone())
            .json(reply)
            .send()
            .await;
        let (event, status, retry, wait) = match result {
            Ok(response) if response.status().is_success() => return,
            Ok(response) => {
                let status = response.status().as_u16();
                (
                    "uploadHttpError",
                    Some(status),
                    matches!(status, 408 | 429 | 502..=504),
                    retry_after(response.headers()),
                )
            }
            Err(_) => ("uploadNetworkError", None, true, Duration::ZERO),
        };
        record(&connection.state, None, event, status).await;
        if !retry || attempt == 2 {
            return;
        }
        time::sleep(wait.max(Duration::from_secs(1 << attempt)) + jitter()).await;
    }
}
