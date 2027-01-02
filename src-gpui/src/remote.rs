use super::*;

pub(super) fn s3_size_label(bytes: u64) -> String {
    browser::size_label(bytes)
}
use std::sync::Arc;
pub(super) mod browser;
mod auth_dialog;
use auth_dialog::{AuthDialog, AuthKind};
mod connection;
pub(super) use connection::InactiveForm;
mod file_actions;
pub(crate) use file_actions::{OverwritePrompt, UploadQuestion, ask_overwrite};
mod local_tab;
mod monitor;
mod server_os;
mod sftp_connection;
mod ssh_tab;
mod terminal;
pub(super) use sftp_connection::{connection_diagram, connection_spinner};
pub(crate) use terminal::init_terminal_keys;
pub(crate) use monitor::ActiveMonitor;
pub(crate) use local_tab::LocalTab;
use std::time::{Duration, Instant};
use yassh_gpui::{
    config::SshConfig,
    secrets,
    sftp::{files, subsystem, utils},
    ssh::{
        auth::SessionAuth,
        session::{self, ConnectOutcome, Connection, SecretPrompt, SshError},
    },
};

enum Phase {
    Form,
    Fingerprint(String),
    Challenge(Connection, SecretPrompt),
    Ready(Connection),
}

struct RequestError {
    message: String,
    reconnect: bool,
}

impl From<String> for RequestError {
    fn from(message: String) -> Self {
        Self { message, reconnect: false }
    }
}

impl From<SshError> for RequestError {
    fn from(error: SshError) -> Self {
        let reconnect = error.is_connection_error();
        let message = match error {
            SshError::ConnectTimeout => "common.tcpTimeout".into(),
            SshError::AuthRejected => "terminal.authFailed".into(),
            SshError::PrivateKey(e)
                if matches!(e.failure, yassh_gpui::keys::PrivateKeyFailure::Passphrase) =>
            {
                "errors.keyPassphraseRequired".into()
            }
            SshError::PrivateKey(e) => e.localized(),
            SshError::VaultLocked => "errors.vaultLocked".into(),
            SshError::Localized(message) => message,
            SshError::Io(error) => {
                yassh_gpui::i18n::t("errors.socketError", &[("message", &error.to_string())])
            }
            _ => "common.networkError".into(),
        };
        Self { message, reconnect }
    }
}

#[derive(Default)]
struct Directory {
    path: String,
    entries: Arc<[files::FileEntry]>,
}

pub struct Remote {
    tab: usize,
    pending: Option<tokio::task::AbortHandle>,
    saved: Option<SshConfig>,
    unsaved_os: Option<String>,
    draft: connection::Draft,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    secret: Entity<InputState>,
    auth_dialog: AuthDialog,
    forwarding_auth: Arc<SessionAuth>,
    terminal: Option<Entity<terminal::Terminal>>,
    monitoring: bool,
    ssh_connect_requested: bool,
    reconnect_at: Option<Instant>,
    phase: Phase,
    approved_fingerprint: Option<String>,
    fingerprint_focus: FocusHandle,
    error: Option<String>,
    files: bool,
    sftp_started: bool,
    dir: Directory,
    browser: browser::Browser,
}

impl Remote {
    fn accepts_external_file_drop(&self) -> bool {
        self.files
            && matches!(self.phase, Phase::Ready(_))
            && !self.dir.path.is_empty()
            && self.pending.is_none()
            && self.browser.dialog.is_none()
    }

    pub fn forwarding_profile(&self, cx: &App) -> Option<(SshConfig, Arc<SessionAuth>)> {
        let server = self.saved
            .clone()
            .or_else(|| matches!(self.phase, Phase::Ready(_)).then(|| self.profile(cx)))?;
        Some((server, self.forwarding_auth.clone()))
    }

    pub fn connected_server_id(&self) -> Option<String> {
        if matches!(self.phase, Phase::Ready(_)) {
            self.saved.as_ref().and_then(|server| server.id.clone())
        } else {
            None
        }
    }
}

impl Client {
    pub(crate) fn accepts_external_file_drop(&self) -> bool {
        matches!(self.page, Page::Remote(tab) if self.remotes.get(&tab).is_some_and(Remote::accepts_external_file_drop)
            || self.s3_tabs.get(&tab).is_some_and(crate::s3_tab::S3Tab::accepts_file_drop))
    }

    pub(crate) fn drop_external_files_in_current_directory(
        &mut self,
        paths: &ExternalPaths,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Page::Remote(tab) = self.page
            && self.s3_tabs.get(&tab).is_some_and(crate::s3_tab::S3Tab::accepts_file_drop)
        {
            self.upload_s3(tab, paths.paths().to_vec(), None, w, cx);
            return;
        }
        if let Page::Remote(tab) = self.page
            && let Some(remote) = self.remotes.get(&tab)
            && remote.accepts_external_file_drop()
        {
            let path = remote.dir.path.clone();
            self.drop_external_files(tab, &path, paths, w, cx);
        }
    }

    pub fn close_remote(&mut self, tab: usize, cx: &mut Context<Self>) {
        let adjacent = self.remove_tab_from_order(tab);
        self.inactive_forms.remove(&tab);
        if self.local_tabs.remove(&tab).is_some()
            || self.mcp_tabs.remove(&tab).is_some()
            || self.close_s3(tab)
            || self.close_forwarding(tab)
        {
            if self.page == Page::Remote(tab) {
                self.page = adjacent;
            }
            cx.notify();
            return;
        }
        let Some(remote) = self.remotes.remove(&tab) else {
            return;
        };
        if let Some(task) = remote.pending {
            task.abort();
        }
        if let Phase::Ready(conn) | Phase::Challenge(conn, _) = remote.phase {
            self.runtime.spawn(async move {
                conn.disconnect("Tab closed").await;
            });
        }
        if self.page == Page::Remote(tab) {
            self.page = if remote.files { Page::Home } else { adjacent };
        }
        cx.notify();
    }

    pub fn open_remote(
        &mut self,
        index: Option<usize>,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = index.map(|i| self.config.favorites[i].clone());
        if let Some(server) = saved.as_ref().filter(|server| server.s3.is_some()) {
            self.open_s3(Some(server.clone()), false, window, cx);
            return;
        }
        self.open_remote_profile(saved, files, window, cx);
    }

    pub(super) fn open_remote_profile(
        &mut self,
        saved: Option<SshConfig>,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.allocate_tab();
        let server = saved.clone().unwrap_or_default();
        let auto_connect = saved.is_some() && !server.user_name().is_empty();
        let secret = input(String::new(), true, window, cx);
        cx.subscribe_in(&secret, window, move |this, _, event, window, cx| {
            if this.page != Page::Remote(tab) || !this.remotes.contains_key(&tab) {
                return;
            }
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_remote_auth(tab, window, cx);
            } else {
                cx.notify();
            }
        })
        .detach();
        secret.update(cx, |s, cx| s.set_placeholder("••••••••", window, cx));
        let draft = connection::Draft::new(self, window, cx);
        let host = input(server.host.clone(), false, window, cx);
        let port = input(server.effective_port().to_string(), false, window, cx);
        let user = input(
            if saved.is_none() {
                "root".into()
            } else {
                server.user
            },
            false,
            window,
            cx,
        );
        user.update(cx, |s, cx| s.set_placeholder("root", window, cx));
        host.update(cx, |s, cx| s.set_placeholder("127.0.0.1", window, cx));
        for state in [&host, &port, &user] {
            cx.subscribe(state, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
        }
        cx.subscribe_in(&user, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && this.page == Page::Remote(tab)
                && this.remotes.get(&tab).is_some_and(Remote::needs_login)
            {
                this.submit_remote_auth(tab, window, cx);
            }
        })
        .detach();
        self.remotes.insert(
            tab,
            Remote {
                tab,
                pending: None,
                saved,
                unsaved_os: None,
                files,
                phase: Phase::Form,
                approved_fingerprint: None,
                fingerprint_focus: cx.focus_handle(),
                sftp_started: false,
                dir: Directory::default(),
                browser: browser::Browser::new(cx),
                error: None,
                terminal: None,
                monitoring: false,
                ssh_connect_requested: false,
                reconnect_at: None,
                draft,
                host,
                port,
                user,
                secret,
                auth_dialog: AuthDialog::default(),
                forwarding_auth: Arc::default(),
            },
        );
        self.page = Page::Remote(tab);
        cx.notify();
        if auto_connect {
            self.connect(tab, window, cx);
        } else if self.remotes[&tab].needs_login() {
            self.focus_remote_tab(tab, window, cx);
        }
    }

    fn schedule_reconnect(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let deadline = cx.background_executor().now() + Duration::from_secs(5);
        self.remotes.get_mut(&tab).unwrap().reconnect_at = Some(deadline);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let waiting = this.update_in(cx, |this, window, cx| {
                    let Some(remote) = this.remotes.get_mut(&tab) else {
                        return false;
                    };
                    if remote.reconnect_at != Some(deadline) {
                        return false;
                    }
                    if cx.background_executor().now() < deadline {
                        cx.notify();
                        return true;
                    }
                    remote.reconnect_at = None;
                    if !remote.files {
                        this.restart_ssh(tab, window, cx);
                    } else if matches!(remote.phase, Phase::Ready(_)) {
                        this.retry_sftp(tab, window, cx);
                    } else {
                        this.connect(tab, window, cx);
                    }
                    false
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    // Не применяем результат после закрытия вкладки или начала другого запроса.
    fn request<T: Send + 'static>(
        &mut self,
        tab: usize,
        job: impl Future<Output = Result<T, RequestError>> + Send + 'static,
        finish: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.get_mut(&tab) else {
            return;
        };
        if remote.pending.is_some() {
            return;
        }
        remote.reconnect_at = None;
        remote.error = None;
        let task = self.runtime.spawn(job);
        let id = task.id();
        remote.pending = Some(task.abort_handle());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err("common.error".to_owned().into()));
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(remote) = this.remotes.get_mut(&tab) else {
                    return;
                };
                if remote.pending.as_ref().map(|t| t.id()) != Some(id) {
                    return;
                }
                remote.pending = None;
                remote.browser.set_directory_loading(false, cx);
                match result {
                    Ok(value) => finish(this, value, window, cx),
                    Err(RequestError { message: key, reconnect }) => {
                        let submitted = remote.auth_dialog.submitting.take().is_some();
                        let auth_error = matches!(key.as_str(), "terminal.authFailed" | "errors.keyPassphraseRequired");
                        if auth_error {
                            let had_input = !remote.secret.read(cx).value().is_empty()
                                || (remote.auth_dialog.selected_key.is_some() && key == "terminal.authFailed");
                            remote.auth_dialog.rejected(&key, had_input);
                            remote.forwarding_auth = Arc::default();
                        } else if submitted {
                            remote.auth_dialog = AuthDialog::default();
                            remote.approved_fingerprint = None;
                        }
                        // Ответ на интерактивный запрос не должен уйти как пароль при повторе.
                        if auth_error || submitted {
                            remote.secret.update(cx, |input, cx| {
                                input.set_value("", window, cx);
                                input.set_masked(true, window, cx);
                                if auth_error && this.page == Page::Remote(tab) {
                                    input.focus(window, cx);
                                }
                            });
                        }
                        if reconnect && remote.dir.path.is_empty() {
                            remote.error = Some(key);
                            this.schedule_reconnect(tab, window, cx);
                        } else if remote.files && matches!(remote.phase, Phase::Ready(_)) {
                            if remote.dir.path.is_empty() {
                                remote.error = Some(key.clone());
                            }
                            this.notify_error("common.error", &key, cx);
                        } else {
                            remote.error = Some(key);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.remotes.get_mut(&tab) else { return };
        remote.reconnect_at = None;
        if !remote.files && remote.terminal.as_ref().is_none_or(|terminal| !terminal.read(cx).is_fitted()) {
            remote.ssh_connect_requested = true;
            remote.error = None;
            self.prepare_ssh_terminal(tab, window, cx);
            cx.notify();
            return;
        }
        self.connect_remote(tab, false, window, cx);
    }

    fn accept_fingerprint(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.connect_remote(tab, true, window, cx);
    }

    fn connect_remote(
        &mut self,
        tab: usize,
        accept_fingerprint: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.remotes.get_mut(&tab) else {
            return;
        };
        if r.pending.is_some() {
            return;
        }
        if matches!(r.phase, Phase::Ready(_))
            || matches!(r.phase, Phase::Fingerprint(_)) != accept_fingerprint
        {
            return;
        }
        let mut server = r.profile(cx);
        let kind = r.auth_kind();
        let submit_key = r.auth_dialog.key_tab && kind.is_some();
        if submit_key {
            r.auth_dialog.selected_key = r.auth_dialog.key_draft.take();
            r.secret.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.set_masked(true, window, cx);
            });
        }
        if let Some(key) = &r.auth_dialog.selected_key {
            key.apply(&mut server);
        }
        let invalid = if server.host.is_empty() {
            Some("connection.hostRequired")
        } else if server.port == 0 {
            Some("forward.invalidPort")
        } else if server.user.is_empty() {
            Some("terminal.loginRequired")
        } else {
            None
        };
        if let Some(key) = invalid {
            r.error = Some(key.into());
            cx.notify();
            return;
        }
        if server.auth_type_is_key()
            && r.saved.is_none()
            && server.private_key_path.is_none()
            && server.private_key.is_none()
        {
            r.error = Some("connection.keyNotSet".into());
            cx.notify();
            return;
        }
        let secret = r.secret.read(cx).value().to_string();
        if r.files {
            r.sftp_started = true;
        }
        let mut challenge = None;
        match std::mem::replace(&mut r.phase, Phase::Form) {
            Phase::Challenge(conn, _) if submit_key => {
                self.runtime.spawn(async move { conn.disconnect("Switching to key").await });
            }
            Phase::Challenge(conn, prompt) => challenge = Some((conn, prompt)),
            Phase::Fingerprint(value) => r.approved_fingerprint = Some(value),
            _ => {}
        }
        if r.approved_fingerprint.is_some() {
            server.fingerprint.clone_from(&r.approved_fingerprint);
        }

        // Данные текущей попытки не должны повторно записываться при автоподключении.
        let mut entered = r.auth_dialog.entered.take().unwrap_or_default();
        if submit_key {
            entered = SessionAuth::default();
        }
        if let Some(auth_dialog::AuthKey::Encrypted(key)) = &r.auth_dialog.selected_key {
            entered.private_key = Some(key.clone());
        }
        let one_time = matches!(challenge, Some((_, SecretPrompt::Password { reusable: false, .. })));
        if !secret.is_empty() && !submit_key && !one_time {
            let passphrase = match kind {
                Some(AuthKind::Passphrase) => true,
                Some(AuthKind::Password) => false,
                _ => server.auth_type_is_key(),
            };
            if passphrase {
                entered.key_passphrase = Some(secret.clone());
            } else {
                entered = SessionAuth { password: Some(secret.clone()), ..Default::default() };
                server.auth_type = Some("password".into());
            }
        }
        r.auth_dialog.begin(kind);
        let auth = if r.auth_dialog.selected_key.is_none()
            && entered.password.is_none() && entered.key_passphrase.is_none()
        {
            (*r.forwarding_auth).clone()
        } else {
            entered.clone()
        };
        let forwarding_auth = auth.clone();
        let profile = server.clone();
        let recover = r.saved.is_some() || server.id.is_some();
        let job = async move {
            let handshake = async {
                if let Some((conn, prompt)) = challenge {
                    return match session::resume_with_secret(
                        &conn,
                        &server,
                        &auth,
                        &prompt,
                        &secret,
                    )
                    .await?
                    {
                        true => Ok(ConnectOutcome::Ready(conn)),
                        false => Err(SshError::AuthRejected),
                    };
                }
                if recover {
                    secrets::ensure_recovered(&config::load()).await;
                }
                session::connect(&server, &auth).await
            };
            tokio::time::timeout(Duration::from_secs(45), handshake)
                .await
                .unwrap_or(Err(SshError::ConnectTimeout))
                .map_err(RequestError::from)
        };
        self.request(
            tab,
            job,
            move |this, outcome, window, cx| {
                let r = this.remotes.get_mut(&tab).unwrap();
                r.auth_dialog.submitting = None;
                r.auth_dialog.key_tab = false;
                if !matches!(outcome, ConnectOutcome::NeedsFingerprint { .. }) {
                    r.secret.update(cx, |s, cx| {
                        s.set_value("", window, cx);
                        s.set_masked(true, window, cx);
                    });
                }
                r.phase = match outcome {
                    ConnectOutcome::NeedsFingerprint { fingerprint } => {
                        Phase::Fingerprint(fingerprint)
                    }
                    ConnectOutcome::NeedsSecret { connection, prompt } => {
                        Phase::Challenge(connection, prompt)
                    }
                    ConnectOutcome::Ready(conn) => Phase::Ready(conn),
                };
                if !matches!(r.phase, Phase::Ready(_)) {
                    if matches!(r.phase, Phase::Challenge(..)) {
                        r.auth_dialog.challenge(entered);
                    }
                    if this.page == Page::Remote(tab) {
                        this.focus_remote_tab(tab, window, cx);
                    }
                    return;
                }
                this.inactive_forms.remove(&tab);
                r.forwarding_auth = Arc::new(forwarding_auth);
                let sftp_connection = match &r.phase {
                    Phase::Ready(conn) if r.files => Some(conn.clone()),
                    _ => None,
                };
                let update_profile = r.saved.is_none() && r.draft.favorite;
                let previous = if update_profile {
                    r.draft.original.clone()
                } else {
                    r.saved.clone().filter(|s| {
                        s.id.is_some() || this.config.favorites.iter().any(|f| catalog::same_server(f, s))
                    })
                };
                let new_key = r.auth_dialog.selected_key.is_some();
                r.auth_dialog = AuthDialog::default();
                r.approved_fingerprint = None;
                let path = profile.sftp_default_directory.clone().unwrap_or_default();
                let initial_commands = profile.initial_commands.clone();
                let result = this.save_connected_profile(profile, previous, update_profile, entered, new_key, cx);
                if let Some(connection) = sftp_connection {
                    this.watch_sftp_connection(tab, connection, window, cx);
                    this.browse(tab, path, window, cx);
                } else {
                    this.start_remote_shell(tab, initial_commands, window, cx);
                }
                let remote = this.remotes.get_mut(&tab).unwrap();
                match result {
                    Ok(Some(saved)) => remote.saved = Some(saved),
                    Ok(None) => {}
                    Err(key) => remote.error = Some(key.into()),
                }
            },
            window,
            cx,
        );
    }

    fn save_connected_profile(
        &mut self,
        mut profile: SshConfig,
        previous: Option<SshConfig>,
        update_profile: bool,
        entered: SessionAuth,
        new_key: bool,
        cx: &mut Context<Self>,
    ) -> Result<Option<SshConfig>, &'static str> {
        if !update_profile && previous.is_none() {
            return Ok(None);
        }
        if let Some(old) = &previous {
            let Some(current) = self.config.favorites.iter().find(|s| catalog::same_server(s, old)) else {
                self.home_state.notice = Some("gpui.catalogConflict");
                self.notify_error("common.error", "gpui.catalogConflict", cx);
                return Err("gpui.catalogConflict");
            };
            if !update_profile {
                let mut next = current.clone();
                if old.user_name().is_empty() {
                    next.user = profile.user;
                }
                if profile.fingerprint != old.fingerprint {
                    next.fingerprint = profile.fingerprint;
                }
                if new_key {
                    next.auth_type = profile.auth_type;
                    next.private_key = profile.private_key;
                    next.private_key_path = profile.private_key_path;
                }
                if next == *current && entered.password.is_none() && entered.key_passphrase.is_none() {
                    return Ok(None);
                }
                profile = next;
            }
        }
        if entered.password.is_some() {
            profile.auth_type = Some("password".into());
            profile.password = entered.password;
        }
        if entered.key_passphrase.is_some() {
            profile.key_passphrase = entered.key_passphrase;
        }
        if profile.id.as_deref().is_none_or(str::is_empty) {
            profile.id = Some(yassh_gpui::paths::new_uuid());
        }
        let id = profile.id.clone();
        if !self.edit_catalog(|config| Remote::store_profile(config, previous.as_ref(), profile), cx) {
            return Err(self.home_state.notice.unwrap_or("gpui.catalogSaveError"));
        }
        // Каталог уже перенёс секреты в защищённое хранилище.
        Ok(self.config.favorites.iter().find(|s| s.id == id).cloned())
    }

    fn browse(&mut self, tab: usize, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.remotes.get_mut(&tab) else {
            return;
        };
        let Phase::Ready(conn) = &r.phase else { return };
        if r.pending.is_some() || r.browser.dialog.is_some() {
            return;
        }
        r.browser.dismiss_menu();
        r.browser.clear_selection();
        if r.files && !r.dir.path.is_empty() && self.page == Page::Remote(tab) {
            r.browser.focus_list(window, cx);
        }
        r.browser.set_directory_loading(true, cx);
        let detect_os = r.dir.path.is_empty() && r.needs_server_os();
        let conn = conn.clone();
        self.request(
            tab,
            async move {
                tokio::time::timeout(Duration::from_secs(45), async {
                    let sftp = subsystem::open_subsystem(&conn)
                        .await
                        .map_err(|error| RequestError::sftp("errors.sftpOpenError", error))?;
                    let path = sftp
                        .canonicalize(if path.is_empty() { "." } else { &path })
                        .await
                        .map_err(|error| RequestError::sftp("errors.readdirError", error))?;
                    let path = utils::remote_utf8(path)?;
                    let entries = files::readdir_for_browser(&sftp, &path)
                        .await
                        .map_err(|error| RequestError::sftp("errors.readdirError", error))?;
                    let dir = Directory {
                        path,
                        entries: entries.into(),
                    };
                    Ok((dir, detect_os.then_some(sftp)))
                })
                .await
                .map_err(|_| SshError::ConnectTimeout)?
            },
            move |this, (dir, sftp), window, cx| {
                let remote = this.remotes.get_mut(&tab).unwrap();
                let opened = remote.dir.path.is_empty();
                if remote.dir.path != dir.path {
                    remote.browser.reset_scroll();
                }
                remote.dir = dir;
                if opened && this.page == Page::Remote(tab) {
                    remote.focus_sftp_content(window, cx);
                }
                if let Some(sftp) = sftp {
                    this.detect_server_os(tab, Some(sftp), cx);
                }
            },
            window,
            cx,
        );
    }
}

impl Remote {
    pub(crate) fn is_sftp_tab(&self) -> bool {
        self.files
    }

    pub fn title(&self, client: &Client, cx: &App) -> String {
        if self.saved.is_none() && self.terminal.is_none() && matches!(self.phase, Phase::Form) {
            if let Some(server) = &self.draft.original {
                return client.t("tabs.editConnection").replace(
                    "{name}",
                    if server.name.is_empty() {
                        &server.host
                    } else {
                        &server.name
                    },
                );
            }
            return client.t("tabs.connection");
        }
        let label = self.saved.as_ref().map_or_else(
            || {
                let host = self.host.read(cx).value();
                let label = self.draft.name.read(cx).value();
                if !label.trim().is_empty() {
                    return label.to_string();
                }
                if host.is_empty() {
                    client.t("gpui.quick")
                } else {
                    host.to_string()
                }
            },
            |s| {
                if s.name.is_empty() {
                    s.host.clone()
                } else {
                    s.name.clone()
                }
            },
        );
        if self.files {
            client.t("tabs.sftp").replace("{name}", &label)
        } else {
            label
        }
    }

    pub fn view(&self, c: &Client, window: &Window, cx: &Context<Client>) -> Div {
        if self.files && let Phase::Fingerprint(value) = &self.phase {
            return self.host_fingerprint(c, value, cx);
        }
        if self.files && (self.sftp_started || self.saved.is_some()) {
            return self.file_browser(c, window, cx);
        }
        if self.saved.is_none() && self.terminal.is_none() && matches!(self.phase, Phase::Form) {
            return self.connection_view(c, window, cx);
        }
        self.ssh_view(c, window, cx)
    }
}
