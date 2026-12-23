use std::io::{ErrorKind, Read};

use tokio::sync::oneshot;
use yassh_gpui::local_pty::{self, OpenedPty};

use super::*;

pub(super) async fn run(
    mut input: mpsc::UnboundedReceiver<String>,
    mut size: watch::Receiver<GridSize>,
    output: mpsc::Sender<Output>,
) {
    if output.is_closed() {
        return;
    }
    let initial = *size.borrow_and_update();
    let opening = tokio::task::spawn_blocking(move || {
        local_pty::open(
            &local_pty::default_shell(),
            &[],
            None,
            initial.cols,
            initial.rows,
        )
    })
    .await;
    let OpenedPty {
        process,
        mut pty,
        mut reader,
        mut child,
    } = match opening {
        Ok(Ok(pty)) => pty,
        Ok(Err(error)) => {
            let _ = output.send(Output::LocalError(error)).await;
            return;
        }
        Err(error) => {
            let _ = output.send(Output::LocalError(error.to_string())).await;
            return;
        }
    };

    // Событие запуска должно прийти раньше первого вывода, в том числе запроса ConPTY о курсоре.
    let _ = output.send(Output::Opened).await;
    let reader_output = output.clone();
    let reading = tokio::task::spawn_blocking(move || {
        let mut buffer = [0; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    // При закрытии вкладки читаем до EOF: ClosePseudoConsole может
                    // ждать, пока будут прочитаны оставшиеся байты.
                    if !reader_output.is_closed() {
                        let _ = reader_output
                            .blocking_send(Output::Data(Bytes::copy_from_slice(&buffer[..read])));
                    }
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });

    let (stop, mut shutdown) = oneshot::channel::<()>();
    let runtime = tokio::runtime::Handle::current();
    let control = tokio::task::spawn_blocking(move || {
        runtime.block_on(async {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown => break,
                    text = input.recv() => {
                        let Some(text) = text else { break };
                        if pty.write(&text).is_err() {
                            break;
                        }
                    }
                    changed = size.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let size = *size.borrow_and_update();
                        if let Err(error) = pty.resize(size.cols, size.rows) {
                            yassh_gpui::logger::warn("LocalTerminal", &format!("Resize failed: {error}"));
                        }
                    }
                }
            }
        });
    });
    let waiting = tokio::task::spawn_blocking(move || child.wait());
    let status = tokio::select! {
        () = output.closed() => None,
        result = waiting => Some(match result {
            Ok(Ok(status)) => Output::LocalExited(status.exit_code() as i32),
            Ok(Err(error)) => Output::LocalError(error.to_string()),
            Err(error) => Output::LocalError(error.to_string()),
        }),
    };
    drop(process);
    let _ = stop.send(());
    if let Some(status) = status {
        let _ = output.send(status).await;
    }
    let _ = control.await;
    let _ = reading.await;
}
