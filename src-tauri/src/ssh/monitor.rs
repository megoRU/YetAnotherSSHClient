use std::time::Duration;

use serde::Serialize;

use super::session::{self, Connection};

#[derive(Serialize)]
pub struct RootDisk {
    pub used: u64,
    pub total: u64,
    pub percent: u32,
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
    pub total: u64,
    pub idle: u64,
    pub ram: u64,
    pub available: u64,
    pub rx: u64,
    pub tx: u64,
    pub uptime: u64,
    pub disk: Option<RootDisk>,
}

impl MonitorSample {
    /// Счётчики Linux снимаются одним запросом вне интерактивного PTY.
    pub async fn collect(connection: &Connection) -> Option<Self> {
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
        let result = session::exec_with_timeout(connection, COMMAND, Duration::from_secs(8))
            .await
            .ok()?;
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
