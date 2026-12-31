use super::*;
use yassh_gpui::ssh::monitor::MonitorSample;

pub(crate) struct ActiveMonitor {
    pub(super) tab: usize,
    connection: Connection,
    pub(super) view: Entity<ServerMonitor>,
}

impl Client {
    fn monitor_favorite(&self, remote: &Remote) -> Option<&SshConfig> {
        let id = remote.saved.as_ref()?.id.as_deref()?;
        self.config
            .favorites
            .iter()
            .find(|server| server.id.as_deref() == Some(id))
    }

    pub(crate) fn ssh_monitoring_enabled(&self, tab: usize) -> bool {
        let Some(remote) = self.remotes.get(&tab) else {
            return false;
        };
        self.monitor_favorite(remote)
            .map_or(remote.monitoring, |server| {
                server.monitoring.unwrap_or(false)
            })
    }

    pub(crate) fn toggle_ssh_monitoring(&mut self, tab: usize, cx: &mut Context<Self>) {
        let enabled = !self.ssh_monitoring_enabled(tab);
        let Some(remote) = self.remotes.get(&tab) else {
            return;
        };
        if let Some(id) = self
            .monitor_favorite(remote)
            .and_then(|server| server.id.clone())
        {
            self.edit_catalog(
                |config| {
                    if let Some(server) = config
                        .favorites
                        .iter_mut()
                        .find(|server| server.id.as_deref() == Some(&id))
                    {
                        server.monitoring = Some(enabled);
                    }
                },
                cx,
            );
        } else {
            self.remotes.get_mut(&tab).unwrap().monitoring = enabled;
            cx.notify();
        }
    }

    pub(crate) fn update_ssh_monitor(&mut self, cx: &mut Context<Self>) {
        let active = match self.page {
            Page::Remote(tab) if self.ssh_monitoring_enabled(tab) => {
                self.remotes.get(&tab).and_then(|remote| {
                    let Phase::Ready(connection) = &remote.phase else {
                        return None;
                    };
                    let ready = if remote.files {
                        !remote.dir.path.is_empty() && !connection.is_closed()
                    } else {
                        remote
                            .terminal
                            .as_ref()
                            .is_some_and(|terminal| terminal.read(cx).is_ready())
                    };
                    ready.then(|| (tab, connection.clone()))
                })
            }
            _ => None,
        };
        let Some((tab, connection)) = active else {
            self.ssh_monitor = None;
            return;
        };
        if self.ssh_monitor.as_ref().is_some_and(|monitor| {
            monitor.tab == tab && Arc::ptr_eq(&monitor.connection.handle, &connection.handle)
        }) {
            return;
        }
        let client = cx.entity().downgrade();
        let view = cx.new(|cx| ServerMonitor::new(client, &self.runtime, connection.clone(), cx));
        self.ssh_monitor = Some(ActiveMonitor {
            tab,
            connection,
            view,
        });
    }
}

pub(super) struct ServerMonitor {
    client: WeakEntity<Client>,
    current: Option<MonitorSample>,
    previous: Option<MonitorSample>,
    unavailable: bool,
    _updates: Task<()>,
}

impl ServerMonitor {
    fn new(
        client: WeakEntity<Client>,
        runtime: &tokio::runtime::Handle,
        connection: Connection,
        cx: &mut Context<Self>,
    ) -> Self {
        let (samples, mut receiver) = tokio::sync::mpsc::channel(1);
        runtime.spawn(async move {
            let mut had_sample = false;
            while !samples.is_closed() {
                let sample = MonitorSample::collect(&connection).await;
                let delay = match (sample.is_some(), had_sample) {
                    (false, _) => 30,
                    (true, false) => 1,
                    (true, true) => 3,
                };
                had_sample = sample.is_some();
                if samples.send(sample).await.is_err() {
                    break;
                }
                tokio::select! {
                    () = samples.closed() => break,
                    () = tokio::time::sleep(Duration::from_secs(delay)) => {}
                }
            }
        });
        let updates = cx.spawn(async move |this, cx| {
            while let Some(sample) = receiver.recv().await {
                if this
                    .update(cx, |monitor, cx| {
                        monitor.unavailable = sample.is_none();
                        monitor.previous = std::mem::replace(&mut monitor.current, sample);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            client,
            current: None,
            previous: None,
            unavailable: false,
            _updates: updates,
        }
    }
}

impl Render for ServerMonitor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(client) = self.client.upgrade() else {
            return div();
        };
        let c = client.read(cx);
        let p = match c.page {
            Page::Remote(tab) if c.remotes.get(&tab).is_some_and(Remote::is_sftp_tab) => {
                c.ui.palette()
            }
            _ => c.ssh_ui_palette(window),
        };
        let metric = |glyph| {
            row()
                .flex_none()
                .gap(px(6.))
                .child(icon(glyph, 14.).text_color(rgb(p.accent)))
        };
        let value = |text: String| {
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(p.text))
                .child(text)
        };
        let bar = row()
            .flex_none()
            .flex_wrap()
            .gap_x(px(20.))
            .gap_y(px(5.))
            .px(px(15.))
            .py(px(7.))
            .border_t_1()
            .border_color(rgba(p.border))
            .bg(rgb(p.background))
            .text_color(rgb(p.muted))
            .text_size(px(c.small_font(2.)));
        let Some(current) = &self.current else {
            return bar.child(metric("activity").child(c.t(if self.unavailable {
                "terminal.monitorError"
            } else {
                "terminal.monitorLoading"
            })));
        };
        let cpu = self
            .previous
            .as_ref()
            .filter(|previous| current.total > previous.total && current.idle >= previous.idle)
            .map_or_else(
                || "—".into(),
                |previous| {
                    let idle = (current.idle - previous.idle) as f64
                        / (current.total - previous.total) as f64;
                    format!("{:.1}%", (100. - idle * 100.).max(0.))
                },
            );
        let bytes = browser::size_label;
        let ram = format!(
            "{} / {}",
            bytes(
                current
                    .ram
                    .saturating_sub(current.available)
                    .saturating_mul(1024)
            ),
            bytes(current.ram.saturating_mul(1024))
        );
        let gb = |kib: u64| {
            c.t("terminal.monitorGb")
                .replace("{size}", &format!("{:.2}", kib as f64 / 1024_f64.powi(2)))
        };
        let disk = metric("hard-drive").child(format!("{} /", c.t("terminal.monitorDisk")));
        let disk = if let Some(d) = &current.disk {
            disk.child(value(format!("{} / {}", gb(d.used), gb(d.total))))
                .child(format!("({}%)", d.percent))
        } else {
            disk.child(value("—".into()))
        };
        let speed = |counter: fn(&MonitorSample) -> u64| {
            self.previous
                .as_ref()
                .filter(|previous| {
                    current.uptime > previous.uptime && counter(current) >= counter(previous)
                })
                .map_or_else(
                    || "—".into(),
                    |previous| {
                        let rate = (counter(current) - counter(previous)) as f64 * 1000.
                            / (current.uptime - previous.uptime) as f64;
                        c.t("terminal.monitorSpeed")
                            .replace("{size}", &bytes(rate.round() as u64))
                    },
                )
        };
        let network = |glyph, tooltip, text| {
            let tooltip = c.t(tooltip);
            metric(glyph)
                .id(glyph)
                .child(value(text))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                })
        };
        bar.child(metric("cpu").child("CPU").child(value(cpu)))
            .child(metric("memory-stick").child("RAM").child(value(ram)))
            .child(disk)
            .child(network(
                "arrow-down",
                "terminal.monitorIn",
                speed(|sample| sample.rx),
            ))
            .child(network(
                "arrow-up",
                "terminal.monitorOut",
                speed(|sample| sample.tx),
            ))
    }
}
