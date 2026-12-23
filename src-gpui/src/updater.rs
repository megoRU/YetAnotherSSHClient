//! The installed clients read this same release manifest. The signature is a
//! base64-wrapped Minisign document with authenticated file and version fields.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui_updater_core::{
    self as engine, Asset, EngineConfig, Error, UpdateEngine, UpdateSource, Verification, Version,
    VersionBinding,
};
use serde::Deserialize;
use std::{collections::HashMap, path::Path, process::Command, time::Duration};

const ENDPOINT: &str =
    "https://github.com/megoRU/YetAnotherSSHClient/releases/latest/download/latest.json";
const BASE: &str = "https://github.com/megoRU/YetAnotherSSHClient/releases/download/";
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Deserialize)]
struct Manifest {
    version: String,
    notes: Option<String>,
    platforms: HashMap<String, Package>,
}
#[derive(Deserialize)]
struct Package {
    url: String,
    signature: String,
    #[serde(default)]
    size: u64,
    sha256: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Release {
    pub version: String,
    pub notes: Option<String>,
    inner: engine::Release,
}

#[derive(Clone, Copy)]
pub(crate) enum Progress {
    Downloading(u64, Option<u64>),
    Verifying,
}

pub(crate) struct Downloaded {
    _lock: std::fs::File,
    artifact: engine::Artifact,
    release: engine::Release,
    directory: tempfile::TempDir,
    #[cfg(target_os = "linux")]
    rollback: Option<(engine::Artifact, engine::Release)>,
}

fn decode(s: &str) -> engine::Result<String> {
    let bad = || Error::Signature("Некорректный формат подписи".into());
    String::from_utf8(STANDARD.decode(s.trim()).map_err(|_| bad())?).map_err(|_| bad())
}

fn key() -> engine::Result<String> {
    decode(include_str!("../updater.pub"))?
        .lines()
        .nth(1)
        .map(str::to_owned)
        .ok_or_else(|| Error::Signature("Отсутствует публичный ключ".into()))
}

fn platform() -> engine::Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("windows-x86_64"),
        ("macos", "aarch64") => Ok("darwin-aarch64"),
        ("macos", "x86_64") => Ok("darwin-x86_64"),
        #[cfg(target_os = "linux")]
        ("linux", arch) => {
            if engine::current_install_root()? != std::env::current_exe()? {
                return match arch {
                    "x86_64" => Ok("linux-x86_64"),
                    "aarch64" => Ok("linux-aarch64"),
                    _ => Err(Error::UnsupportedPlatform("Linux")),
                };
            }
            if arch == "x86_64" && std::env::current_exe()? == Path::new("/usr/bin/yassh-client") {
                match std::fs::read_to_string("/usr/share/yassh-client/package")
                    .as_deref()
                    .map(str::trim)
                {
                    Ok("deb") => return Ok("linux-x86_64-deb"),
                    Ok("rpm") => return Ok("linux-x86_64-rpm"),
                    _ => {}
                }
            }
            Err(Error::Location("Unknown installation".into()))
        }
        _ => Err(Error::UnsupportedPlatform("YASSH")),
    }
}

fn parse(json: &str, target: &str, restore: bool) -> engine::Result<engine::Release> {
    let mut m: Manifest = serde_json::from_str(json).map_err(|e| Error::Parse(e.to_string()))?;
    let version = Version::parse(m.version.strip_prefix('v').unwrap_or(&m.version))
        .map_err(|e| Error::Parse(e.to_string()))?;
    // Older releases may have no signed version or use the build-time file name.
    // They never qualify as upgrades. Rollback is limited to the running version.
    if restore {
        if version != current()? {
            return Err(Error::Parse("Wrong rollback version".into()));
        }
    } else if !version.pre.is_empty() || version <= current()? || !m.platforms.contains_key(target)
    {
        return Ok(engine::Release::new(current()?, Asset::new("", "", 0)));
    }
    let package = m
        .platforms
        .remove(target)
        .ok_or_else(|| Error::Parse("Missing package".into()))?;
    let expected = match target {
        "windows-x86_64" => "YASSH-Client-windows-x64.exe",
        "linux-x86_64-deb" => "YASSH-Client-linux-amd64.deb",
        "linux-x86_64-rpm" => "YASSH-Client-linux-x86_64.rpm",
        "linux-x86_64" => "YASSH-Client-linux-amd64.AppImage",
        "linux-aarch64" => "YASSH-Client-linux-arm64.AppImage",
        "darwin-aarch64" => "YASSH-Client-macos-arm64.app.tar.gz",
        "darwin-x86_64" => "YASSH-Client-macos-x64.app.tar.gz",
        _ => return Err(Error::UnsupportedPlatform("YASSH")),
    };
    if !["", "v"]
        .iter()
        .any(|prefix| package.url == format!("{BASE}{prefix}{version}/{expected}"))
        || package.signature.trim().is_empty()
    {
        return Err(Error::Parse("Invalid update URL or signature".into()));
    }
    let mut release =
        engine::Release::new(version, Asset::new(expected, package.url, package.size))
            .with_minisign_signature(decode(&package.signature)?);
    release.notes = m.notes.filter(|n| !n.trim().is_empty());
    release.sha256 = package.sha256;
    Ok(release)
}

struct Source;
impl UpdateSource for Source {
    fn fetch_latest(&self) -> engine::Result<engine::Release> {
        fetch_manifest(ENDPOINT, false)
    }
}

fn fetch_manifest(endpoint: &str, restore: bool) -> engine::Result<engine::Release> {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(30)))
        .build();
    let body = config
        .new_agent()
        .get(endpoint)
        .call()
        .and_then(|mut r| r.body_mut().with_config().limit(2_000_000).read_to_string())
        .map_err(|e| Error::Http(e.to_string()))?;
    parse(&body, platform()?, restore)
}

fn current() -> engine::Result<Version> {
    Version::parse(VERSION).map_err(|e| Error::Parse(e.to_string()))
}

fn config() -> engine::Result<EngineConfig> {
    Ok(EngineConfig::new(current()?)
        .minisign_public_key(key()?)
        // The legacy channel uses Minisign on all OSes and .app.tar.gz on macOS.
        // Validate the extracted Info.plist and ad-hoc signature before the swap.
        .code_signing(engine::CodeSigning::Off)
        .bundle_version(engine::BundleVersion::Ignore)
        .verification(Verification::Signature)
        .version_binding(VersionBinding::Required)
        .max_download_size(1024 * 1024 * 1024))
}

pub(crate) fn check() -> Result<Option<Release>, String> {
    let engine = UpdateEngine::new(Source, config().map_err(|e| e.to_string())?);
    engine.check().map_err(|e| e.to_string()).map(|r| {
        r.map(|inner| {
            let version = inner.version.to_string();
            let notes = inner.notes.as_deref().and_then(normalize_release_notes);
            Release {
                version,
                notes,
                inner,
            }
        })
    })
}

pub(crate) fn fetch_release_notes(version: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct GithubRelease {
        body: Option<String>,
    }
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .new_agent();
    for tag in [version.to_owned(), format!("v{version}")] {
        let response = agent
            .get(format!(
                "https://api.github.com/repos/megoRU/YetAnotherSSHClient/releases/tags/{tag}"
            ))
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "YetAnotherSSHClient")
            .call();
        if let Ok(mut response) = response
            && let Ok(body) = response
                .body_mut()
                .with_config()
                .limit(2_000_000)
                .read_to_string()
            && let Ok(release) = serde_json::from_str::<GithubRelease>(&body)
            && let Some(notes) = release.body.filter(|notes| !notes.trim().is_empty())
        {
            return normalize_release_notes(&notes);
        }
    }
    None
}

fn normalize_release_notes(notes: &str) -> Option<String> {
    let mut notes = notes
        .replace("\\r\\n", "\n")
        .replace("\\n", "\n")
        .replace("\r\n", "\n");
    let html = regex::Regex::new(r"(?is)<[a-z][^>]*>").unwrap();
    let rules: &[(&str, &str)] = if html.is_match(&notes) {
        &[
            (r"(?i)</(?:li|p|div|h[1-6])>|<br\s*/?>", "\n"),
            (r"(?i)<li>", "• "),
            (r"<[^>]+>", ""),
        ]
    } else {
        &[
            (r"(?m)^#{1,6}\s+", ""),
            (r"(?m)^\s*[*+-]\s+", "• "),
            (r"\*\*(.*?)\*\*|__(.*?)__", "$1$2"),
            (r"\*(.*?)\*|_(.*?)_", "$1$2"),
            (r"\x60([^\x60]+)\x60", "$1"),
            (r"\[([^\]]+)\]\(([^)]+)\)", "$1 ($2)"),
        ]
    };
    for (pattern, replacement) in rules {
        notes = regex::Regex::new(pattern)
            .unwrap()
            .replace_all(&notes, *replacement)
            .into_owned();
    }
    let notes = notes
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!notes.is_empty()).then_some(notes)
}

fn verify(path: &Path, release: &engine::Release) -> engine::Result<()> {
    let sig = release
        .signature
        .as_deref()
        .ok_or_else(|| Error::Signature("Нет подписи".into()))?;
    let comment = engine::verify::verify_minisign_file(path, &[&key()?], sig)?;
    if engine::verify::signed_version(&comment) != Some(release.version.to_string().as_str())
        || !comment
            .split_whitespace()
            .any(|field| field.strip_prefix("file:") == Some(&release.asset.name))
    {
        return Err(Error::Signature(
            "Подпись не соответствует версии или файлу".into(),
        ));
    }
    Ok(())
}

pub(crate) fn download(
    release: &Release,
    mut progress: impl FnMut(Progress),
) -> Result<Downloaded, String> {
    let mut fetch = || -> engine::Result<Downloaded> {
        let cache = dirs::cache_dir()
            .ok_or_else(|| Error::Location("Каталог кеша недоступен".into()))?
            .join("com.yash.client.updates");
        std::fs::create_dir_all(&cache)?;
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(cache.join("update.lock"))?;
        lock.try_lock()
            .map_err(|_| Error::Install("Обновление уже выполняется в другом окне".into()))?;
        #[cfg(windows)]
        let directory = {
            ensure_installer_idle(&cache)?;
            let dir = tempfile::Builder::new()
                .prefix("yassh-update-")
                .tempdir_in(&cache)?;
            std::fs::write(dir.path().join(".owned"), b"YASSH Client")?;
            dir
        };
        #[cfg(not(windows))]
        let directory = tempfile::Builder::new().prefix("yassh-update-").tempdir()?;
        let config = config()?.download_dir(directory.path().join("package"));
        // System packages are installed by the package manager with a native
        // authorization prompt. Only the download directory needs to be writable.
        #[cfg(target_os = "linux")]
        let config = if matches!(platform()?, "linux-x86_64-deb" | "linux-x86_64-rpm") {
            config.install_root(directory.path().join("package"))
        } else {
            config
        };
        let engine = UpdateEngine::new(Source, config);
        let artifact = engine.download(&release.inner, |done, total| {
            progress(Progress::Downloading(done, total))
        })?;
        // A system package cannot be restored by replacing /usr/bin alone.
        // Keep the exact signed package for the running version until restart succeeds.
        #[cfg(target_os = "linux")]
        let rollback = if matches!(platform()?, "linux-x86_64-deb" | "linux-x86_64-rpm") {
            let previous = fetch_manifest(&format!("{BASE}{VERSION}/latest.json"), true)?;
            let dir = directory.path().join("previous");
            let previous_engine = UpdateEngine::new(Source, config_for_restore(&dir)?);
            let backup = previous_engine.download(&previous, |_, _| {})?;
            verify(backup.path(), &previous)?;
            Some((backup, previous))
        } else {
            None
        };
        progress(Progress::Verifying);
        verify(artifact.path(), &release.inner)?;
        Ok(Downloaded {
            _lock: lock,
            artifact,
            release: release.inner.clone(),
            #[cfg(target_os = "linux")]
            rollback,
            directory,
        })
    };

    fetch().map_err(|e| e.to_string())
}

#[cfg(windows)]
fn ensure_installer_idle(cache: &Path) -> std::io::Result<()> {
    std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(cache.join("install.lock"))?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn cleanup_packages() {
    let Some(cache) = dirs::cache_dir().map(|dir| dir.join("com.yash.client.updates")) else {
        return;
    };
    if !cache.is_dir() {
        return;
    }
    for _ in 0..60 {
        if ensure_installer_idle(&cache).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    cleanup_idle(&cache);
}

#[cfg(windows)]
fn cleanup_idle(cache: &Path) {
    let Ok(lock) = std::fs::File::options()
        .read(true)
        .write(true)
        .open(cache.join("update.lock"))
    else {
        return;
    };
    if lock.try_lock().is_err() || ensure_installer_idle(cache).is_err() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("yassh-update-")
            && entry
                .file_type()
                .is_ok_and(|t| t.is_dir() && !t.is_symlink())
            && std::fs::read(entry.path().join(".owned")).is_ok_and(|tag| tag == b"YASSH Client")
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub(crate) fn prepare_install(package: &Downloaded) -> Result<(), String> {
    let path = package.artifact.path();
    if package.release.version <= current().map_err(|e| e.to_string())? {
        return Err("Версия уже установлена".into());
    }
    verify(path, &package.release).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn install(package: Downloaded) -> Result<(), String> {
    prepare_install(&package)?;
    install_platform(package).map_err(|e| e.to_string())
}

pub(crate) fn ready() {
    if let Some(path) = std::env::var_os("YASSH_UPDATE_READY") {
        let _ = std::fs::File::create_new(path);
    }
}

#[cfg(windows)]
fn install_platform(package: Downloaded) -> engine::Result<()> {
    let exe = std::env::current_exe()?;
    if exe.file_name().and_then(|n| n.to_str()) != Some("yassh-client.exe")
        || !exe.with_file_name("uninstall.exe").is_file()
    {
        return Err(Error::Location(
            "Установка доступна в установленном YASSH Client".into(),
        ));
    }
    use std::os::windows::process::CommandExt;
    let mut command = Command::new(package.artifact.path());
    command
        .args(["/S", "/UPDATE", "/R"])
        .arg(format!("/PARENT={}", std::process::id()));
    let mut child = command
        .raw_arg(format!("/D={}", exe.parent().unwrap().display()))
        .spawn()?;
    // The installer holds an exclusive handle until it has accepted or rolled back the launch.
    let cache = package.directory.path().parent().unwrap();
    for _ in 0..200 {
        if child.try_wait()?.is_some() {
            return Err(Error::Install("Установщик завершился до запуска".into()));
        }
        if ensure_installer_idle(cache).is_err_and(|e| e.raw_os_error() == Some(32)) {
            let _ = package.directory.keep();
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(Error::Install("Установщик не подтвердил запуск".into()))
}

#[cfg(unix)]
fn start_checked(path: &Path, directory: &Path) -> std::io::Result<()> {
    crate::instance::handoff(|| launch_and_wait(path, directory))
}

#[cfg(unix)]
fn launch_and_wait(path: &Path, directory: &Path) -> std::io::Result<()> {
    let ready = directory.join("ready");
    let mut command = Command::new(path);
    #[cfg(target_os = "linux")]
    command
        .env_remove("APPDIR")
        .env_remove("APPIMAGE")
        .env_remove("LD_LIBRARY_PATH");
    let mut child = command.env("YASSH_UPDATE_READY", &ready).spawn()?;
    for _ in 0..300 {
        if child.try_wait()?.is_some() {
            break;
        }
        if ready.is_file() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(std::io::Error::other("Update failed to start"))
}

#[cfg(target_os = "macos")]
fn install_platform(package: Downloaded) -> engine::Result<()> {
    let root = engine::current_install_root()?;
    if root.extension().is_none_or(|ext| ext != "app") {
        return Err(Error::Location(
            "Перенесите YASSH Client в «Программы»".into(),
        ));
    }
    use std::{
        ffi::{CString, c_char},
        os::unix::ffi::OsStrExt,
    };
    // Stage on the destination volume. An atomic exchange leaves the previous
    // bundle in our private directory until Launch Services accepts the new one.
    let staging = tempfile::Builder::new()
        .prefix(".yassh-update-")
        .tempdir_in(
            root.parent()
                .ok_or_else(|| Error::Location("YASSH Client.app".into()))?,
        )?;
    let candidate = staging.path().join("YASSH Client.app");
    if !Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(package.artifact.path())
        .arg("-C")
        .arg(staging.path())
        .status()?
        .success()
    {
        return Err(Error::Install("Invalid app archive".into()));
    }
    for (field, expected) in [
        ("CFBundleIdentifier", "com.yash.client"),
        (
            "CFBundleShortVersionString",
            &package.release.version.to_string(),
        ),
        ("CFBundleExecutable", "yassh-client"),
    ] {
        let value = Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", &format!("Print :{field}")])
            .arg(candidate.join("Contents/Info.plist"))
            .output()?;
        if !value.status.success() || String::from_utf8_lossy(&value.stdout).trim() != expected {
            return Err(Error::Install(format!("Invalid {field}")));
        }
    }
    if !Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&candidate)
        .status()?
        .success()
    {
        return Err(Error::Install(
            "Ошибка проверки подписи приложения macOS".into(),
        ));
    }
    let exchange = || -> std::io::Result<()> {
        unsafe extern "C" {
            fn renamex_np(old: *const c_char, new: *const c_char, flags: u32) -> i32;
        }
        const RENAME_SWAP: u32 = 0x00000002;
        let old = CString::new(root.as_os_str().as_bytes())?;
        let new = CString::new(candidate.as_os_str().as_bytes())?;
        // SAFETY: both path buffers are NUL-terminated and live through the call.
        if unsafe { renamex_np(old.as_ptr(), new.as_ptr(), RENAME_SWAP) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    };
    exchange()?;
    if start_checked(
        &root.join("Contents/MacOS/yassh-client"),
        package.directory.path(),
    )
    .is_err()
    {
        if let Err(e) = exchange() {
            return Err(Error::Install(format!(
                "{e}. Резервная копия: {}",
                staging.keep().display()
            )));
        }
        return Err(Error::Install(
            "Не удалось перезапустить YASSH Client".into(),
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn config_for_restore(dir: &Path) -> engine::Result<EngineConfig> {
    Ok(config()?
        .install_root(dir.to_path_buf())
        .download_dir(dir.to_path_buf()))
}

#[cfg(target_os = "linux")]
fn install_system(
    path: &Path,
    deb: bool,
    restore: bool,
) -> engine::Result<std::process::ExitStatus> {
    let mut command = Command::new("/usr/bin/pkexec");
    if deb {
        command.args(["/usr/bin/dpkg", "--install"]);
    } else {
        command.args(["/usr/bin/rpm", "-U"]);
        if restore {
            command.args(["--oldpackage", "--replacepkgs"]);
        }
    }
    Ok(command.arg(path).status()?)
}

#[cfg(target_os = "linux")]
fn install_platform(package: Downloaded) -> engine::Result<()> {
    let root = engine::current_install_root()?;
    if matches!(platform()?, "linux-x86_64" | "linux-aarch64") {
        use std::{fs, os::unix::fs::PermissionsExt};
        let parent = root
            .parent()
            .ok_or_else(|| Error::Location("AppImage".into()))?;
        let backup = tempfile::Builder::new()
            .prefix(".yassh-backup-")
            .tempdir_in(parent)?;
        let old = backup.path().join("previous.AppImage");
        let mode = fs::metadata(&root)?.permissions().mode() & 0o777;
        fs::copy(&root, &old)?;
        fs::File::open(&old)?.sync_all()?;
        let mut next = tempfile::NamedTempFile::new_in(parent)?;
        std::io::copy(
            &mut fs::File::open(package.artifact.path())?,
            next.as_file_mut(),
        )?;
        next.as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
        next.as_file().sync_all()?;
        verify(next.path(), &package.release)?;
        drop(next.persist(&root).map_err(|e| e.error)?);
        if let Err(e) = fs::File::open(parent)
            .and_then(|dir| dir.sync_all())
            .and_then(|_| start_checked(&root, package.directory.path()))
        {
            if let Err(restore) = fs::rename(&old, &root) {
                return Err(Error::Install(format!(
                    "{restore}. Резервная копия: {}",
                    backup.keep().display()
                )));
            }
            return Err(e.into());
        }
    } else {
        let deb = platform()? == "linux-x86_64-deb";
        let Some((old, previous)) = &package.rollback else {
            return Err(Error::Install("Missing rollback package".into()));
        };
        let status = install_system(package.artifact.path(), deb, false)?;
        if matches!(status.code(), Some(126 | 127)) {
            return Err(Error::Install("Authorization cancelled".into()));
        }
        if !status.success() || start_checked(&root, package.directory.path()).is_err() {
            verify(old.path(), previous)?;
            if !install_system(old.path(), deb, true).is_ok_and(|s| s.success()) {
                return Err(Error::Install(format!(
                    "Rollback package: {}",
                    package.directory.keep().display()
                )));
            }
            return Err(Error::Install("Restored previous package".into()));
        }
    }
    Ok(())
}
