use std::io::{Read, Write};
#[cfg(not(windows))]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(not(windows))]
use portable_pty::ChildKiller;
use portable_pty::{Child, CommandBuilder, MasterPty, NativePtySystem, PtySize, PtySystem};

pub struct LocalPty {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
}

impl LocalPty {
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        self.master
            .resize(pty_size(cols, rows))
            .map_err(|error| error.to_string())
    }

    pub fn write(&mut self, data: &str) -> std::io::Result<()> {
        self.writer.write_all(data.as_bytes())?;
        self.writer.flush()
    }
}

pub struct ShellProcess {
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    #[cfg(not(windows))]
    killer: Box<dyn ChildKiller + Send + Sync>,
    #[cfg(not(windows))]
    exited: Arc<AtomicBool>,
}

pub struct ShellChild {
    child: Box<dyn Child + Send + Sync>,
    #[cfg(not(windows))]
    exited: Arc<AtomicBool>,
}

impl ShellChild {
    pub fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }

    pub fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
        let status = self.child.wait()?;
        #[cfg(not(windows))]
        self.exited.store(true, Ordering::Release);
        Ok(status)
    }
}

#[cfg(not(windows))]
impl Drop for ShellProcess {
    fn drop(&mut self) {
        if !self.exited.load(Ordering::Acquire) {
            let _ = self.killer.kill();
        }
    }
}

pub struct OpenedPty {
    pub process: ShellProcess,
    pub pty: LocalPty,
    pub reader: Box<dyn Read + Send>,
    pub child: ShellChild,
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Вызывается в блокирующем потоке. Оболочка наследует окружение приложения.
pub fn open(
    shell: &str,
    args: &[String],
    cwd: Option<&str>,
    cols: u16,
    rows: u16,
) -> Result<OpenedPty, String> {
    let system = NativePtySystem::default();
    let pair = system
        .openpty(pty_size(cols, rows))
        .map_err(|error| format!("Не удалось создать PTY: {error}"))?;
    let mut command = CommandBuilder::new(shell);
    for arg in args {
        command.arg(arg);
    }
    if let Some(directory) = cwd {
        command.cwd(directory);
    }
    command.env("TERM", "xterm-256color");

    #[cfg(windows)]
    let job = windows_job::create().map_err(|error| error.to_string())?;
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|error| format!("Не удалось прочитать PTY: {error}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|error| error.to_string())?;
    let child = pair
        .slave
        .spawn_command(command)
        .map_err(|error| format!("Не удалось запустить оболочку: {error}"))?;
    #[cfg(windows)]
    if let Err(error) = windows_job::assign(&job, child.as_ref()) {
        let _ = child.clone_killer().kill();
        return Err(error.to_string());
    }
    drop(pair.slave);
    #[cfg(not(windows))]
    let exited = Arc::new(AtomicBool::new(false));
    let process = ShellProcess {
        #[cfg(windows)]
        _job: job,
        #[cfg(not(windows))]
        killer: child.clone_killer(),
        #[cfg(not(windows))]
        exited: exited.clone(),
    };
    Ok(OpenedPty {
        pty: LocalPty {
            master: pair.master,
            writer,
        },
        reader,
        child: ShellChild {
            child,
            #[cfg(not(windows))]
            exited,
        },
        process,
    })
}

/// Оболочка по умолчанию для текущей платформы.
///
/// На Windows предпочитаем PowerShell, затем оболочку из `COMSPEC` и `cmd.exe`;
/// на Unix берём `SHELL`, затем типовые пути и `/bin/sh`.
pub fn default_shell() -> String {
    if cfg!(target_os = "windows") {
        // PowerShell даёт ожидаемые для интерактивного терминала команды
        // (например, `clear`/`cls`) и доступен в поддерживаемых Windows.
        if let Some(shell) = find_on_path("pwsh.exe") {
            return shell;
        }
        if let Ok(system_root) = std::env::var("SystemRoot") {
            let windows_powershell = std::path::Path::new(&system_root)
                .join("System32\\WindowsPowerShell\\v1.0\\powershell.exe");
            if windows_powershell.is_file() {
                return windows_powershell.to_string_lossy().into_owned();
            }
        }
        if let Ok(comspec) = std::env::var("COMSPEC") {
            if !comspec.is_empty() {
                return comspec;
            }
        }
        for candidate in ["C:\\Windows\\System32\\cmd.exe", "C:\\cmd.exe"] {
            if std::path::Path::new(candidate).exists() {
                return candidate.to_owned();
            }
        }
        "cmd.exe".to_owned()
    } else {
        if let Ok(shell) = std::env::var("SHELL") {
            if !shell.is_empty() {
                return shell;
            }
        }
        for candidate in ["/bin/bash", "/bin/zsh", "/bin/sh"] {
            if std::path::Path::new(candidate).exists() {
                return candidate.to_owned();
            }
        }
        "/bin/sh".to_owned()
    }
}

fn find_on_path(executable: &str) -> Option<String> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|directory| directory.join(executable))
        .find(|candidate| candidate.is_file())
        .map(|candidate| candidate.to_string_lossy().into_owned())
}

#[cfg(windows)]
mod windows_job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr;

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    pub(super) fn create() -> io::Result<OwnedHandle> {
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // Дескриптор не наследуется. При выходе Windows закрывает его и
        // завершает всю группу процессов локального терминала.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let result = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub(super) fn assign(job: &OwnedHandle, child: &dyn portable_pty::Child) -> io::Result<()> {
        let process = child
            .as_raw_handle()
            .ok_or_else(|| io::Error::other("Missing shell process handle"))?;
        let result = unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
