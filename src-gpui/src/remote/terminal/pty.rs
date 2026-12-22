use std::time::Duration;

use russh::{Channel, ChannelMsg, client::Msg};
use tokio::sync::{mpsc, watch};
use yassh_gpui::ssh::session::{self, Connection};

use super::GridSize;

pub(super) struct Pty {
    pub input: mpsc::UnboundedSender<String>,
    pub size: watch::Sender<GridSize>,
}

pub(super) enum Output {
    Opened,
    Data(ChannelMsg),
    Ended { failed: bool },
}

impl Pty {
    pub fn spawn(
        runtime: &tokio::runtime::Handle,
        connection: Connection,
        size: GridSize,
        initial_commands: Option<String>,
    ) -> (Self, mpsc::Receiver<Output>) {
        let (input, input_rx) = mpsc::unbounded_channel();
        let (size, size_rx) = watch::channel(size);
        let (output, output_rx) = mpsc::channel(64);
        runtime.spawn(async move {
            let failed = tokio::select! {
                _ = output.closed() => return,
                result = run(&connection, input_rx, size_rx, initial_commands, &output) => result.is_err(),
            };
            let _ = output.send(Output::Ended { failed }).await;
        });
        (Self { input, size }, output_rx)
    }
}

async fn run(
    connection: &Connection,
    mut input: mpsc::UnboundedReceiver<String>,
    mut size: watch::Receiver<GridSize>,
    initial_commands: Option<String>,
    output: &mpsc::Sender<Output>,
) -> Result<(), ()> {
    let channel = tokio::time::timeout(Duration::from_secs(20), async {
        let mut channel = session::open_session_channel(connection)
            .await
            .map_err(|_| ())?;
        let initial_size = *size.borrow_and_update();
        channel
            .request_pty(
                true,
                "xterm-256color",
                initial_size.cols.into(),
                initial_size.rows.into(),
                0,
                0,
                &[],
            )
            .await
            .map_err(|_| ())?;
        wait_for_reply(&mut channel).await?;
        channel.request_shell(true).await.map_err(|_| ())?;
        wait_for_reply(&mut channel).await?;
        Ok::<_, ()>(channel)
    })
    .await
    .map_err(|_| ())??;
    let (mut reader, writer) = channel.split();
    output.send(Output::Opened).await.map_err(|_| ())?;
    let read = async {
        while let Some(message) = reader.wait().await {
            match message {
                ChannelMsg::Data { .. } | ChannelMsg::ExtendedData { .. } => {
                    output.send(Output::Data(message)).await.map_err(|_| ())?;
                }
                ChannelMsg::Eof | ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok(())
    };
    let write = async {
        let initial_delay = tokio::time::sleep(Duration::from_millis(100));
        tokio::pin!(initial_delay);
        let mut initial_commands = initial_commands;
        loop {
            tokio::select! {
                text = input.recv() => {
                    let Some(text) = text else { return Ok(()) };
                    writer.data_bytes(text).await.map_err(|_| ())?;
                }
                changed = size.changed() => {
                    changed.map_err(|_| ())?;
                    let size = *size.borrow_and_update();
                    writer.window_change(size.cols.into(), size.rows.into(), 0, 0).await.map_err(|_| ())?;
                }
                () = &mut initial_delay, if initial_commands.is_some() => {
                    if let Some(commands) = initial_commands.take() {
                        for line in commands.lines().filter(|line| !line.trim().is_empty()) {
                            writer.data_bytes(format!("{line}\n")).await.map_err(|_| ())?;
                        }
                    }
                }
            }
        }
    };
    let result = tokio::select! {
        result = read => result,
        result = write => result,
    };
    let _ = writer.close().await;
    result
}

async fn wait_for_reply(channel: &mut Channel<Msg>) -> Result<(), ()> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof) | None => {
                return Err(());
            }
            _ => {}
        }
    }
}
