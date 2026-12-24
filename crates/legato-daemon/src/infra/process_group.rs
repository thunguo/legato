use std::io::Read;
use std::process::{Command as StdCommand, Stdio};
use std::time::{Duration, Instant};

use process_wrap::std::{
    CommandWrap as StdCommandWrap, KillOnDrop as StdKillOnDrop,
};
use process_wrap::tokio::{
    ChildWrapper as TokioChildWrapper, CommandWrap as TokioCommandWrap,
    KillOnDrop as TokioKillOnDrop,
};

#[cfg(unix)]
use process_wrap::std::ProcessGroup as StdProcessGroup;
#[cfg(unix)]
use process_wrap::tokio::ProcessGroup as TokioProcessGroup;

#[cfg(windows)]
use process_wrap::std::JobObject as StdJobObject;
#[cfg(windows)]
use process_wrap::tokio::JobObject as TokioJobObject;

/// Spawn an async child isolated in its own OS process group (Unix) / Job Object (Windows)
/// with `KillOnDrop` so sub-processes spawned by shells or CLIs never escape as orphans.
pub fn spawn_tokio_process_group(
    cmd: tokio::process::Command,
) -> std::io::Result<Box<dyn TokioChildWrapper>> {
    let mut wrap = TokioCommandWrap::from(cmd);
    #[cfg(unix)]
    {
        wrap.wrap(TokioProcessGroup::leader());
    }
    #[cfg(windows)]
    {
        wrap.wrap(TokioJobObject);
    }
    wrap.wrap(TokioKillOnDrop);
    wrap.spawn()
}

/// Gracefully terminate a process-group-wrapped Tokio child:
/// send `SIGTERM` to the entire process group, wait up to `grace`, then escalate to `SIGKILL`.
pub async fn graceful_terminate_tokio(
    child: &mut Box<dyn TokioChildWrapper>,
    grace: Duration,
) {
    if child.try_wait().ok().flatten().is_some() {
        return;
    }
    #[cfg(unix)]
    {
        const SIGTERM: i32 = 15;
        let _ = child.signal(SIGTERM);
        if tokio::time::timeout(grace, child.wait()).await.is_ok() {
            return;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = grace;
    }
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
}

/// Output captured from a bounded-timeout synchronous process-group command.
#[derive(Debug)]
pub struct BoundedCommandOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
}

/// Run a blocking `std::process::Command` in an isolated process group with a hard wall-clock
/// timeout and concurrent pipe readers (zero pipe deadlock, zero orphan descendants).
pub fn run_std_command_with_timeout(
    mut cmd: StdCommand,
    timeout: Duration,
) -> std::io::Result<BoundedCommandOutput> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut wrap = StdCommandWrap::from(cmd);
    #[cfg(unix)]
    {
        wrap.wrap(StdProcessGroup::leader());
    }
    #[cfg(windows)]
    {
        wrap.wrap(StdJobObject);
    }
    wrap.wrap(StdKillOnDrop);
    let mut child = wrap.spawn()?;

    let stdout_pipe = child.stdout().take();
    let stderr_pipe = child.stderr().take();

    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait()? {
            Some(st) => break Some(st),
            None => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    #[cfg(unix)]
                    {
                        const SIGTERM: i32 = 15;
                        let _ = child.signal(SIGTERM);
                    }
                    let grace_end = Instant::now() + Duration::from_millis(500);
                    let mut exited = None;
                    while Instant::now() < grace_end {
                        if let Ok(Some(st)) = child.try_wait() {
                            exited = Some(st);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    if exited.is_some() {
                        break exited;
                    }
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();

    Ok(BoundedCommandOutput {
        success: !timed_out && status.is_some_and(|s| s.success()),
        stdout,
        stderr,
        timed_out,
    })
}
