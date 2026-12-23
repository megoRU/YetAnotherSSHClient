use std::time::Duration;

use russh_sftp::client::{error as sftp_error, SftpSession};

use crate::ssh::session::{self, Connection};

/// Таймаут открытия SFTP-подсистемы.
///
/// Сервер может не ответить на запрос SFTP (например, подсистема отключена) —
/// без таймаута операция висела бы навсегда.
const SUBSYSTEM_TIMEOUT: Duration = Duration::from_secs(30);

/// Открывает SFTP-подсистему на соединении с таймаутом.
pub async fn open_subsystem(connection: &Connection) -> Result<SftpSession, sftp_error::Error> {
    let channel = session::open_session_channel(connection).await.map_err(sftp_transport_error)?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(sftp_transport_error)?;
    match tokio::time::timeout(SUBSYSTEM_TIMEOUT, SftpSession::new(channel.into_stream())).await {
        Ok(result) => result,
        // Таймаут оставляем на уровне текста ошибки: SFTP-подсистема может быть
        // отключена на сервере, и код ответа в этом случае отсутствует.
        Err(_) => Err(sftp_error::Error::UnexpectedBehavior("SFTP subsystem timeout".to_owned())),
    }
}

/// Приводит ошибку транспорта russh к типу ошибок russh-sftp.
fn sftp_transport_error(error: impl std::fmt::Display) -> sftp_error::Error {
    sftp_error::Error::UnexpectedBehavior(error.to_string())
}
