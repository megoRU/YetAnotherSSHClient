//! Локальный SSH-проброс, общий для Tauri и GPUI.

use std::net::SocketAddr;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

use crate::ssh::session::Connection;

pub struct ForwardServer {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ForwardServer {
    pub fn bind_address(address: &str, port: u16) -> Result<SocketAddr, String> {
        format!("{address}:{port}")
            .parse()
            .map_err(|_| crate::i18n::t("forward.invalidLocalAddress", &[("address", address)]))
    }

    pub async fn listen(
        id: &str,
        connection: &Connection,
        bind: SocketAddr,
        remote_address: &str,
        remote_port: u16,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind(bind).await.map_err(|err| {
            crate::i18n::t(
                "forward.bindFailed",
                &[("address", &bind.to_string()), ("error", &err.to_string())],
            )
        })?;
        crate::logger::info(
            "SSH",
            &format!(
                "Local server listening on {bind} -> {remote_address}:{remote_port} (ID: {id})"
            ),
        );

        let handle = connection.handle.clone();
        let origin_address = bind.ip().to_string();
        let remote_address = remote_address.to_owned();
        let (stop, mut stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut streams = JoinSet::new();
            loop {
                let accepted = tokio::select! {
                    biased;
                    _ = &mut stopped => break,
                    _ = streams.join_next(), if !streams.is_empty() => continue,
                    accepted = listener.accept() => accepted,
                };
                let Ok((mut stream, _)) = accepted else {
                    break;
                };
                let handle = handle.clone();
                let origin_address = origin_address.clone();
                let remote_address = remote_address.clone();
                streams.spawn(async move {
                    let channel = {
                        let guard = handle.lock().await;
                        guard
                            .channel_open_direct_tcpip(
                                remote_address.as_str(),
                                u32::from(remote_port),
                                origin_address.as_str(),
                                u32::from(bind.port()),
                            )
                            .await
                    };
                    let Ok(channel) = channel else {
                        let _ = stream.shutdown().await;
                        return;
                    };
                    let mut remote = channel.into_stream();
                    if let Err(err) = tokio::io::copy_bidirectional(&mut stream, &mut remote).await
                    {
                        crate::logger::debug("SSH", &format!("Port forward ended: {err}"));
                    }
                });
            }
            drop(listener);
            streams.shutdown().await;
        });
        Ok(Self { stop, task })
    }

    /// Дожидается освобождения порта перед повторным запуском.
    pub async fn shutdown(self) {
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
}
