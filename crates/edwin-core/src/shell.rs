//! Running shell commands: cancellable, output captured to a log file and a
//! short tail, PATH kept current after installers change it.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::RwLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const TAIL_LINES: usize = 120;
/// How long to keep reading after the command exits: a daemon it started
/// (Gradle, MSBuild nodes) may hold the output pipes open for good.
const DRAIN: Duration = Duration::from_millis(1500);

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("취소됨")]
    Cancelled,
    #[error("시간 초과")]
    Timeout,
    #[error("실행할 수 없음: {0}")]
    Spawn(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct RunOutput {
    pub code: Option<i32>,
    pub tail: String,
    pub log_path: Option<PathBuf>,
}

impl RunOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// The PATH that child processes get. Installers write the new PATH to the
/// registry, which a running process never sees, so it is re-read after each
/// install.
#[derive(Debug, Default)]
pub struct ShellEnv {
    path: RwLock<Option<OsString>>,
}

impl ShellEnv {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn path(&self) -> Option<OsString> {
        self.path.read().unwrap().clone()
    }

    /// Re-read the machine and user PATH (Windows) or add the usual tool
    /// folders a GUI-launched process lacks (macOS, Linux).
    pub async fn refresh(&self) {
        let fresh = fresh_path().await;
        if let Some(p) = fresh {
            *self.path.write().unwrap() = Some(p);
        }
    }
}

#[cfg(windows)]
async fn fresh_path() -> Option<OsString> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')",
    ]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .ok()?
        .ok()?;
    let registry = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if registry.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    let push = |parts: &mut Vec<String>, p: String| {
        let p = p.trim().to_string();
        if !p.is_empty() && !parts.iter().any(|q| q.eq_ignore_ascii_case(&p)) {
            parts.push(p);
        }
    };
    for p in registry.split(';') {
        push(&mut parts, p.to_string());
    }
    // Folders some installers use without touching PATH until next login.
    if let Some(home) = dirs::home_dir() {
        push(
            &mut parts,
            home.join(".cargo").join("bin").display().to_string(),
        );
    }
    if let Some(appdata) = dirs::data_dir() {
        push(&mut parts, appdata.join("npm").display().to_string());
    }
    if let Some(cur) = std::env::var_os("PATH") {
        for p in cur.to_string_lossy().split(';') {
            push(&mut parts, p.to_string());
        }
    }
    Some(OsString::from(parts.join(";")))
}

#[cfg(not(windows))]
async fn fresh_path() -> Option<OsString> {
    let mut parts: Vec<String> = std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let mut extra = vec![
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".to_string(),
    ];
    if let Some(home) = dirs::home_dir() {
        extra.push(home.join(".cargo/bin").display().to_string());
        extra.push(home.join("go/bin").display().to_string());
    }
    for e in extra {
        if !parts.contains(&e) && Path::new(&e).is_dir() {
            parts.push(e);
        }
    }
    Some(OsString::from(parts.join(":")))
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn shell_command(cmdline: &str) -> Command {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd.exe");
        // UTF-8 code page so Korean Windows output is readable.
        cmd.raw_arg(format!("/D /S /C \"chcp 65001>nul & {cmdline}\""));
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(cmdline);
        cmd.process_group(0);
        cmd
    }
}

/// Windows job holding the command and everything it starts, so cancel
/// reaches grandchildren that outlived their parent, and closing Edwin ends
/// the build.
#[cfg(windows)]
struct ProcessJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for ProcessJob {}

#[cfg(windows)]
unsafe impl Sync for ProcessJob {}

#[cfg(windows)]
impl ProcessJob {
    fn assign(child: &tokio::process::Child) -> Option<Self> {
        use windows_sys::Win32::System::JobObjects::*;
        let process = child.raw_handle()?;
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let job = Self(job);
            (job.set_kill_on_close(true) && AssignProcessToJobObject(job.0, process as _) != 0)
                .then_some(job)
        }
    }

    fn set_kill_on_close(&self, on: bool) -> bool {
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            if on {
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            }
            SetInformationJobObject(
                self.0,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0
        }
    }

    fn terminate(&self) {
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
        }
    }

    /// After a normal exit: leave daemons the command started running.
    fn release(self) {
        self.set_kill_on_close(false);
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(not(windows))]
struct ProcessJob;

#[cfg(not(windows))]
impl ProcessJob {
    fn assign(_: &tokio::process::Child) -> Option<Self> {
        None
    }
    fn terminate(&self) {}
    fn release(self) {}
}

async fn kill_tree(child: &mut tokio::process::Child, job: Option<&ProcessJob>) {
    if let Some(job) = job {
        job.terminate();
    } else if let Some(pid) = child.id() {
        #[cfg(windows)]
        {
            let mut k = Command::new("taskkill.exe");
            k.args(["/PID", &pid.to_string(), "/T", "/F"]);
            k.creation_flags(CREATE_NO_WINDOW);
            k.stdout(Stdio::null()).stderr(Stdio::null());
            let _ = k.status().await;
        }
        #[cfg(not(windows))]
        {
            let _ = Command::new("kill")
                .args(["-TERM", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
    }
    let _ = child.kill().await;
}

async fn pump(reader: impl AsyncRead + Unpin, tx: mpsc::UnboundedSender<String>) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                // Progress bars redraw with \r: keep the last frame.
                let line = line
                    .trim_end_matches(['\r', '\n'])
                    .rsplit('\r')
                    .next()
                    .unwrap_or("")
                    .to_string();
                if tx.send(line).is_err() {
                    break;
                }
            }
        }
    }
}

pub struct RunOptions<'a> {
    pub cwd: Option<&'a Path>,
    pub env: &'a ShellEnv,
    pub cancel: &'a CancellationToken,
    pub log_path: Option<PathBuf>,
    pub timeout: Option<Duration>,
}

/// Run `cmdline` in the platform shell. `on_line` sees every output line
/// (stdout and stderr interleaved).
pub async fn run(
    cmdline: &str,
    opts: RunOptions<'_>,
    mut on_line: impl FnMut(&str),
) -> Result<RunOutput, RunError> {
    let mut cmd = shell_command(cmdline);
    if let Some(cwd) = opts.cwd {
        cmd.current_dir(cwd);
    }
    if let Some(p) = opts.env.path() {
        cmd.env("PATH", p);
    }
    // No stdin, and no Git credential prompt nobody could answer. (Not CI=1:
    // some builds turn warnings into errors under CI.)
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    // cmd.exe would otherwise run a "git.bat" or "npm.cmd" planted in the
    // repository before the real tool on PATH.
    cmd.env("NoDefaultCurrentDirectoryInExePath", "1");
    // Build servers that outlive the build and keep its output pipes open.
    cmd.env("MSBUILDDISABLENODEREUSE", "1");
    cmd.env("UseSharedCompilation", "false");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn()?;
    let job = ProcessJob::assign(&child);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let out = child
        .stdout
        .take()
        .map(|s| tokio::spawn(pump(s, tx.clone())));
    let err = child
        .stderr
        .take()
        .map(|s| tokio::spawn(pump(s, tx.clone())));
    drop(tx);

    let mut log = match &opts.log_path {
        Some(p) => {
            if let Some(dir) = p.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            let mut f = tokio::fs::File::create(p).await.ok();
            if let Some(f) = f.as_mut() {
                let header = format!(
                    "$ {cmdline}\n# cwd: {}\n\n",
                    opts.cwd
                        .map(|c| c.display().to_string())
                        .unwrap_or_default()
                );
                let _ = f.write_all(header.as_bytes()).await;
            }
            f
        }
        None => None,
    };

    let mut tail: VecDeque<String> = VecDeque::with_capacity(TAIL_LINES);
    let deadline = opts.timeout.map(|t| tokio::time::Instant::now() + t);
    let sleep_until = async {
        match deadline {
            Some(d) => tokio::time::sleep_until(d).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(sleep_until);

    let drain = tokio::time::sleep(Duration::from_secs(u32::MAX as u64));
    tokio::pin!(drain);
    let mut lines_open = true;
    let mut exited = None;
    let status = loop {
        if let Some(status) = exited
            && !lines_open
        {
            break status;
        }
        tokio::select! {
            line = rx.recv(), if lines_open => match line {
                Some(line) => {
                    if let Some(f) = log.as_mut() {
                        let _ = f.write_all(line.as_bytes()).await;
                        let _ = f.write_all(b"\n").await;
                    }
                    on_line(&line);
                    if tail.len() == TAIL_LINES { tail.pop_front(); }
                    tail.push_back(line);
                }
                None => lines_open = false,
            },
            status = child.wait(), if exited.is_none() => {
                exited = Some(status?);
                drain.as_mut().reset(tokio::time::Instant::now() + DRAIN);
            }
            _ = &mut drain, if exited.is_some() => lines_open = false,
            _ = opts.cancel.cancelled() => {
                kill_tree(&mut child, job.as_ref()).await;
                if let Some(f) = log.as_mut() { let _ = f.write_all("\n# 사용자가 취소함\n".as_bytes()).await; }
                return Err(RunError::Cancelled);
            }
            _ = &mut sleep_until => {
                kill_tree(&mut child, job.as_ref()).await;
                return Err(RunError::Timeout);
            }
        }
    };
    for h in [out, err].into_iter().flatten() {
        h.abort();
    }
    if let Some(job) = job {
        job.release();
    }
    if let Some(f) = log.as_mut() {
        let _ = f
            .write_all(format!("\n# 종료 코드: {:?}\n", status.code()).as_bytes())
            .await;
        let _ = f.flush().await;
    }
    Ok(RunOutput {
        code: status.code(),
        tail: tail.into_iter().collect::<Vec<_>>().join("\n"),
        log_path: opts.log_path,
    })
}

/// Run a short read-only command and return its trimmed output, or `None`
/// when it is missing or fails.
pub async fn capture(
    cmdline: &str,
    cwd: Option<&Path>,
    env: &ShellEnv,
    cancel: &CancellationToken,
) -> Result<Option<String>, RunError> {
    let mut text = String::new();
    let out = run(
        cmdline,
        RunOptions {
            cwd,
            env,
            cancel,
            log_path: None,
            timeout: Some(Duration::from_secs(30)),
        },
        |l| {
            text.push_str(l);
            text.push('\n');
        },
    )
    .await;
    match out {
        Ok(o) if o.success() => Ok(Some(text.trim().to_string())),
        Ok(_) => Ok(None),
        Err(RunError::Cancelled) => Err(RunError::Cancelled),
        Err(_) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn captures_output_and_exit_code() {
        let env = ShellEnv::new();
        let cancel = CancellationToken::new();
        let out = run(
            "echo hello && echo oops 1>&2 && exit 3",
            RunOptions {
                cwd: None,
                env: &env,
                cancel: &cancel,
                log_path: None,
                timeout: None,
            },
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(out.code, Some(3));
        assert!(out.tail.contains("hello") && out.tail.contains("oops"));
    }

    #[tokio::test]
    async fn returns_when_a_grandchild_keeps_the_pipes_open() {
        let env = ShellEnv::new();
        let cancel = CancellationToken::new();
        let cmd = if cfg!(windows) {
            "start /b ping -n 8 127.0.0.1 >nul & echo done"
        } else {
            "(sleep 8 &) ; echo done"
        };
        let started = std::time::Instant::now();
        let out = run(
            cmd,
            RunOptions {
                cwd: None,
                env: &env,
                cancel: &cancel,
                log_path: None,
                timeout: Some(Duration::from_secs(20)),
            },
            |_| {},
        )
        .await
        .unwrap();
        assert!(out.success() && out.tail.contains("done"));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn cancel_kills_the_process() {
        let env = ShellEnv::new();
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            c2.cancel();
        });
        let started = std::time::Instant::now();
        let r = run(
            if cfg!(windows) {
                "ping -n 30 127.0.0.1"
            } else {
                "sleep 30"
            },
            RunOptions {
                cwd: None,
                env: &env,
                cancel: &cancel,
                log_path: None,
                timeout: None,
            },
            |_| {},
        )
        .await;
        assert!(matches!(r, Err(RunError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
