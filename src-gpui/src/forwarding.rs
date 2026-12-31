use super::*;
mod view;
use std::sync::Arc;

use yassh_gpui::{
    config::SshConfig,
    secrets,
    ssh::{
        auth::SessionAuth,
        forward::ForwardServer,
        session::{self, ConnectOutcome, Connection},
    },
};

struct ActiveForward {
    listener: ForwardServer,
    connection: Connection,
    url: Option<reqwest::Url>,
}

impl ActiveForward {
    async fn shutdown(self) {
        self.listener.shutdown().await;
        self.connection.disconnect("port forwarding stopped").await;
    }
}

struct Fingerprint {
    value: String,
    previous: Option<String>,
}

enum StartOutcome {
    Fingerprint(Fingerprint),
    Active(ActiveForward),
}

enum Phase {
    Form,
    Starting(tokio::task::AbortHandle),
    Fingerprint(Fingerprint),
    Active(ActiveForward),
    Stopping(Option<reqwest::Url>),
}

pub struct ForwardTab {
    server: SshConfig,
    auth: Arc<SessionAuth>,
    local_address: Entity<InputState>,
    local_port: Entity<InputState>,
    remote_host: Entity<InputState>,
    remote_address: Entity<InputState>,
    remote_port: Entity<InputState>,
    confirm_focus: FocusHandle,
    phase: Phase,
    error: Option<String>,
}

impl ForwardTab {
    pub fn server(&self) -> &SshConfig {
        &self.server
    }

    fn server_name(&self) -> &str {
        if self.server.name.is_empty() {
            &self.server.host
        } else {
            &self.server.name
        }
    }

    pub fn title(&self, client: &Client) -> String {
        let name = if self.server.name.is_empty() {
            format!("{}@{}", self.server.user, self.server.host)
        } else {
            self.server.name.clone()
        };
        format!("{}: {name}", client.t("forward.title"))
    }

    pub(crate) fn confirming_fingerprint(&self) -> bool {
        matches!(self.phase, Phase::Fingerprint(_))
    }

    pub fn focus_confirmation(&self, w: &mut Window, cx: &mut App) {
        if matches!(self.phase, Phase::Fingerprint(_)) {
            self.confirm_focus.focus(w, cx);
        }
    }
}

struct Endpoints {
    local_address: String,
    local_port: u16,
    remote_address: String,
    remote_port: u16,
}

impl Endpoints {
    fn url(&self) -> Option<reqwest::Url> {
        let address = self.local_address.trim();
        let host = match address {
            "" | "0.0.0.0" => "127.0.0.1".into(),
            "::" => "[::1]".into(),
            address if address.contains(':') && !address.starts_with('[') => format!("[{address}]"),
            address => address.to_owned(),
        };
        let url = reqwest::Url::parse(&format!("http://{host}:{}", self.local_port)).ok()?;
        (url.username().is_empty() && url.password().is_none()).then_some(url)
    }

    async fn start(
        self,
        mut server: SshConfig,
        auth: Arc<SessionAuth>,
        trusted: Option<String>,
    ) -> Result<StartOutcome, String> {
        let retry = trusted.is_some();
        secrets::ensure_recovered(&config::load()).await;
        if let Some(trusted) = trusted {
            server.fingerprint = Some(trusted);
        } else {
            server = config::with_stored_fingerprint(&server);
        }
        let connection = match session::connect(&server, &auth)
            .await
            .map_err(|error| error.localized())?
        {
            ConnectOutcome::Ready(connection) => connection,
            ConnectOutcome::NeedsSecret { .. } => return Err("terminal.authFailed".into()),
            ConnectOutcome::NeedsFingerprint { fingerprint } => {
                if retry {
                    return Err("terminal.fingerprintRequired".into());
                }
                return Ok(StartOutcome::Fingerprint(Fingerprint {
                    value: fingerprint,
                    previous: server.fingerprint,
                }));
            }
        };
        let id = format!("forward:{}:{}", server.host, self.local_port);
        let listener = async {
            let bind = ForwardServer::bind_address(&self.local_address, self.local_port)?;
            ForwardServer::listen(
                &id,
                &connection,
                bind,
                &self.remote_address,
                self.remote_port,
            )
            .await
        }
        .await;
        match listener {
            Ok(listener) => Ok(StartOutcome::Active(ActiveForward {
                listener,
                connection,
                url: self.url(),
            })),
            Err(error) => {
                connection.disconnect("port forwarding failed").await;
                Err(error)
            }
        }
    }
}

impl Client {
    pub fn open_forward(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(server) = self.config.favorites.get(index).cloned() {
            self.open_forward_for(server, Arc::default(), w, cx);
        }
    }

    pub fn open_forward_for(
        &mut self,
        server: SshConfig,
        auth: Arc<SessionAuth>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.next_tab;
        self.next_tab += 1;
        let address = |cx: &mut Context<Self>, w: &mut Window| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value("127.0.0.1")
                    .placeholder("127.0.0.1")
            })
        };
        let port = |cx: &mut Context<Self>, w: &mut Window| {
            cx.new(|cx| InputState::new(w, cx).placeholder("80"))
        };
        let forward = ForwardTab {
            local_address: address(cx, w),
            local_port: port(cx, w),
            remote_host: input(server.host.clone(), false, w, cx),
            remote_address: address(cx, w),
            remote_port: port(cx, w),
            server,
            auth,
            confirm_focus: cx.focus_handle(),
            phase: Phase::Form,
            error: None,
        };
        for (field, numeric) in [
            (&forward.local_address, false),
            (&forward.local_port, true),
            (&forward.remote_address, false),
            (&forward.remote_port, true),
        ] {
            cx.subscribe_in(field, w, move |this, field, event, w, cx| match event {
                InputEvent::PressEnter { .. } if this.page == Page::Remote(tab) => {
                    if this
                        .forwards
                        .get(&tab)
                        .is_some_and(|tab| matches!(tab.phase, Phase::Form))
                    {
                        this.toggle_forward(tab, w, cx);
                    }
                }
                InputEvent::Change if numeric => {
                    let value = field.read(cx).value();
                    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
                        let digits: String = value.chars().filter(char::is_ascii_digit).collect();
                        field.update(cx, |field, cx| field.set_value(digits, w, cx));
                    }
                }
                _ => {}
            })
            .detach();
        }
        self.forwards.insert(tab, forward);
        self.page = Page::Remote(tab);
        cx.notify();
    }

    pub fn close_forwarding(&mut self, tab: usize) -> bool {
        let Some(forward) = self.forwards.remove(&tab) else {
            return false;
        };
        match forward.phase {
            Phase::Starting(task) => task.abort(),
            Phase::Active(active) => {
                self.runtime.spawn(active.shutdown());
            }
            _ => {}
        }
        true
    }

    fn toggle_forward(&mut self, tab: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(forward) = self.forwards.get_mut(&tab) else {
            return;
        };
        match forward.phase {
            Phase::Form => self.start_forward(tab, None, w, cx),
            Phase::Active(ref active) => {
                let stopping = Phase::Stopping(active.url.clone());
                let Phase::Active(active) = std::mem::replace(&mut forward.phase, stopping) else {
                    unreachable!();
                };
                let task = self.runtime.spawn(active.shutdown());
                cx.spawn(async move |client, cx| {
                    let _ = task.await;
                    let _ = client.update(cx, |this, cx| {
                        if let Some(forward) = this.forwards.get_mut(&tab) {
                            forward.phase = Phase::Form;
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            }
            _ => {}
        }
    }

    fn start_forward(
        &mut self,
        tab: usize,
        trusted: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(forward) = self.forwards.get_mut(&tab) else {
            return;
        };
        let local = forward.local_port.read(cx).value();
        let remote = forward.remote_port.read(cx).value();
        if local.is_empty() || remote.is_empty() {
            let field = if local.is_empty() {
                &forward.local_port
            } else {
                &forward.remote_port
            };
            field.read(cx).focus_handle(cx).focus(w, cx);
            return;
        }
        let port = |value: &str| value.parse::<u16>().ok().filter(|&value| value != 0);
        let (Some(local_port), Some(remote_port)) = (port(&local), port(&remote)) else {
            forward.error = Some("forward.invalidPort".into());
            cx.notify();
            return;
        };
        let endpoints = Endpoints {
            local_address: forward.local_address.read(cx).value().to_string(),
            local_port,
            remote_address: forward.remote_address.read(cx).value().to_string(),
            remote_port,
        };
        forward.error = None;
        let task = self.runtime.spawn(endpoints.start(
            forward.server.clone(),
            forward.auth.clone(),
            trusted,
        ));
        forward.phase = Phase::Starting(task.abort_handle());
        cx.spawn_in(w, async move |client, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err("common.networkError".into()));
            let _ = client.update_in(cx, |this, w, cx| {
                let Some(forward) = this.forwards.get_mut(&tab) else {
                    return;
                };
                forward.phase = match result {
                    Ok(StartOutcome::Active(active)) => Phase::Active(active),
                    Ok(StartOutcome::Fingerprint(fingerprint)) => Phase::Fingerprint(fingerprint),
                    Err(error) => {
                        forward.error = Some(error);
                        Phase::Form
                    }
                };
                if this.page == Page::Remote(tab) {
                    forward.focus_confirmation(w, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn answer_forward_fingerprint(
        &mut self,
        tab: usize,
        accept: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(forward) = self.forwards.get_mut(&tab) else {
            return;
        };
        let Phase::Fingerprint(fingerprint) = &forward.phase else {
            return;
        };
        if !accept {
            forward.phase = Phase::Form;
            forward.error = Some("terminal.fingerprintRejected".into());
            cx.notify();
            return;
        }
        let value = fingerprint.value.clone();
        let server = &forward.server;
        if server.id.as_deref().is_some_and(|id| !id.is_empty())
            && let Some(index) = self
                .config
                .favorites
                .iter()
                .position(|favorite| catalog::same_server(favorite, server))
            && self.edit_catalog(
                |config| config.favorites[index].fingerprint = Some(value.clone()),
                cx,
            )
        {
            self.forwards.get_mut(&tab).unwrap().server.fingerprint = Some(value.clone());
        }
        self.start_forward(tab, Some(value), w, cx);
    }
}
