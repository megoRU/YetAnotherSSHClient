use std::path::Path;

// Use trusted system paths rather than resolving a privileged program through PATH.
pub(crate) fn installer() -> (&'static str, &'static [&'static str]) {
    for (program, args) in [
        ("/usr/bin/dnf5", &["--assumeyes", "install"][..]),
        ("/usr/bin/dnf", &["--assumeyes", "install"][..]),
        ("/usr/bin/zypper", &["--non-interactive", "install"][..]),
    ] {
        if Path::new(program).is_file() {
            return (program, args);
        }
    }
    ("/usr/bin/rpm", &["-U", "--replacepkgs"])
}

pub(crate) fn install_result(program: &str, output: std::process::Output) -> std::io::Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    Err(std::io::Error::other(format!(
        "RPM update failed ({program}, {}): {detail}",
        output.status
    )))
}

#[cfg(test)]
mod tests {
    #[test]
    fn rpm_transaction_errors_retain_diagnostics() {
        use std::os::unix::process::ExitStatusExt;
        let output = |code, stdout: &str, stderr: &str| std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        };
        assert!(super::install_result("dnf", output(0, "done", "")).is_ok());
        let error = super::install_result("dnf", output(1, "", "missing dependency"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing dependency"));
        assert!(error.contains("dnf"));
        let error = super::install_result("rpm", output(1, "package conflict", ""))
            .unwrap_err()
            .to_string();
        assert!(error.contains("package conflict"));
        assert!(super::install_result("rpm", output(126, "", "")).is_err());
    }

    #[test]
    fn installer_uses_an_absolute_system_path() {
        let (program, args) = super::installer();
        assert!(program.starts_with("/usr/bin/"));
        assert!(!args.is_empty());
    }
}
