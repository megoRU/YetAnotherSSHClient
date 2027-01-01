use super::*;
use russh_sftp::client::SftpSession;
use tokio::io::AsyncReadExt;

const TIMEOUT: Duration = Duration::from_secs(5);

fn os_name(release: &str) -> Option<String> {
    for key in ["PRETTY_NAME=", "NAME=", "ID="] {
        if let Some(value) = release
            .lines()
            .find_map(|line| line.trim().strip_prefix(key))
        {
            let value = value.trim().trim_matches(['"', '\'']).trim();
            if !value.is_empty() && value.len() <= 256 && !value.contains(char::is_control) {
                return Some(value.to_owned());
            }
        }
    }
    None
}

async fn read_os(connection: &Connection, sftp: Option<SftpSession>) -> Option<String> {
    if let Some(sftp) = sftp {
        // На SFTP-сервере выполнение команд может быть запрещено.
        return tokio::time::timeout(TIMEOUT, async {
            for path in ["/etc/os-release", "/usr/lib/os-release"] {
                if let Ok(file) = sftp.open(path.to_owned()).await {
                    let mut text = String::new();
                    file.take(16 * 1024).read_to_string(&mut text).await.ok()?;
                    return os_name(&text);
                }
            }
            None
        })
        .await
        .ok()?;
    }
    let command = "cat /etc/os-release 2>/dev/null || cat /usr/lib/os-release";
    let result = session::exec_with_timeout(connection, command, TIMEOUT)
        .await
        .ok()?;
    if result.code != Some(0) || result.output_truncated {
        return None;
    }
    os_name(&result.stdout)
}

fn missing(os: Option<&str>) -> bool {
    os.is_none_or(|value| value.trim().is_empty())
}

fn favorite_for_os(favorites: &[SshConfig], saved: &SshConfig) -> Option<usize> {
    favorites.iter().position(|server| {
        catalog::same_server(server, saved)
            && server.fingerprint == saved.fingerprint
            && missing(server.os_pretty_name.as_deref())
    })
}

impl Remote {
    pub(super) fn needs_server_os(&self) -> bool {
        missing(
            self.saved
                .as_ref()
                .map_or(self.unsaved_os.as_deref(), |s| s.os_pretty_name.as_deref()),
        )
    }
}

impl Client {
    pub(super) fn detect_server_os(
        &self,
        tab: usize,
        sftp: Option<SftpSession>,
        cx: &mut Context<Self>,
    ) {
        let Phase::Ready(connection) = &self.remotes[&tab].phase else {
            return;
        };
        let handle = connection.handle.clone();
        let connection = connection.clone();
        let task = self
            .runtime
            .spawn(async move { read_os(&connection, sftp).await });
        cx.spawn(async move |this, cx| {
            let Ok(Some(os)) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                let Some(remote) = this.remotes.get_mut(&tab) else {
                    return;
                };
                let Phase::Ready(current) = &remote.phase else {
                    return;
                };
                if !Arc::ptr_eq(&handle, &current.handle) || !remote.needs_server_os() {
                    return;
                }
                cx.notify();
                let Some(saved) = &mut remote.saved else {
                    remote.unsaved_os = Some(os);
                    return;
                };
                saved.os_pretty_name = Some(os.clone());
                let Some(index) = favorite_for_os(&this.config.favorites, saved) else {
                    return;
                };
                this.edit_catalog(
                    |config| config.favorites[index].os_pretty_name = Some(os),
                    cx,
                );
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{SshConfig, favorite_for_os, os_name};

    #[test]
    fn выбирает_название_ос_из_os_release() {
        assert_eq!(
            os_name("ID=ubuntu\nPRETTY_NAME=\"Ubuntu 24.04 LTS\"\r\n").as_deref(),
            Some("Ubuntu 24.04 LTS")
        );
        assert_eq!(
            os_name("PRETTY_NAME=''\nNAME='Arch Linux'").as_deref(),
            Some("Arch Linux")
        );
        assert_eq!(
            os_name("VERSION_ID=12\nID=debian").as_deref(),
            Some("debian")
        );
        assert_eq!(os_name("PRETTY_NAME=\"\"\nUnrelated output"), None);
    }

    #[test]
    fn обновляет_только_копию_пока_адрес_и_ос_не_изменились() {
        let original = SshConfig {
            id: Some("original".into()),
            host: "example.org".into(),
            ..Default::default()
        };
        let copy = SshConfig {
            id: Some("copy".into()),
            ..original.clone()
        };
        let mut favorites = [original, copy.clone()];
        assert_eq!(favorite_for_os(&favorites, &copy), Some(1));
        favorites[1].port = 2222;
        assert_eq!(favorite_for_os(&favorites, &copy), None);
        favorites[1].port = 22;
        favorites[1].os_pretty_name = Some("Debian".into());
        assert_eq!(favorite_for_os(&favorites, &copy), None);
    }
}
