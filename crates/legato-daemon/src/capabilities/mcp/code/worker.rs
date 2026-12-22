//! One process per invocation. The only channel to the host is a bounded JSON pipe.
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{Instant, timeout};

use super::{Error, Result, failed};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Frame {
    Ready,
    Call {
        tool: String,
        args: Value,
    },
    Read {
        id: String,
        offset: usize,
    },
    Done {
        value: Value,
        stdout: String,
        stdout_bytes: usize,
    },
    Error {
        message: String,
    },
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = crate::infra::sandbox::safe_remove_temp_dir(&self.0) {
            tracing::warn!(error = %e, "code worker cleanup failed");
        }
    }
}

pub(super) struct Worker {
    process: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    remaining: Duration,
    _scratch: Scratch,
}

fn executable() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(io_error)?;
    if exe.file_stem().is_some_and(|name| name == "legatod") {
        return Ok(exe);
    }
    // Cargo may put this integration test in deps/ or build/legato-daemon/<hash>/out/.
    // Never search PATH or honor an environment override for the interpreter.
    if exe
        .file_stem()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("phase5_code_mode-"))
        && let Some(dir) = exe
            .ancestors()
            .take(5)
            .find(|p| p.ends_with("deps") || p.ends_with("build"))
        && let Some(profile) = dir.parent()
    {
        return Ok(profile.join(format!("legatod{}", std::env::consts::EXE_SUFFIX)));
    }
    Err(failed("Code Mode requires legatod"))
}

fn io_error(_: std::io::Error) -> Error {
    failed("Code worker unavailable or disconnected")
}

impl Worker {
    pub(super) async fn start() -> Result<Self> {
        let dir = Scratch(
            tempfile::Builder::new()
                .prefix("legato-code-")
                .tempdir()
                .map_err(io_error)?
                .keep(),
        );
        let mut process = Command::new(executable()?)
            .arg("--code-worker")
            .env_clear()
            .current_dir(&dir.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(io_error)?;
        let mut worker = Self {
            stdin: process
                .stdin
                .take()
                .ok_or_else(|| failed("Missing worker input"))?,
            stdout: BufReader::new(
                process
                    .stdout
                    .take()
                    .ok_or_else(|| failed("Missing worker output"))?,
            ),
            process,
            _scratch: dir,
            remaining: Duration::from_secs(1),
        };
        let ready = timeout(Duration::from_secs(3), worker.receive()).await;
        if !matches!(ready, Ok(Ok(Frame::Ready))) {
            worker.stop().await;
            return Err(failed("Code worker did not start"));
        }
        Ok(worker)
    }

    async fn receive(&mut self) -> Result<Frame> {
        const LIMIT: u64 = 5 * 1024 * 1024;
        let mut buf = Vec::new();
        let n = (&mut self.stdout)
            .take(LIMIT + 1)
            .read_until(b'\n', &mut buf)
            .await
            .map_err(io_error)?;
        if n == 0 {
            let status = self.process.wait().await.map_err(io_error)?;
            return Err(failed(if status.code() == Some(65) {
                "Code worker memory limit exceeded"
            } else {
                "Code worker stopped"
            }));
        }
        if n as u64 > LIMIT || buf.last() != Some(&b'\n') {
            return Err(failed("Code worker frame too large or incomplete"));
        }
        serde_json::from_slice(&buf).map_err(|_| failed("Invalid code worker frame"))
    }

    pub(super) async fn turn(&mut self, input: Value) -> Result<Frame> {
        let mut bytes = serde_json::to_vec(&input).map_err(|_| failed("Invalid host response"))?;
        bytes.push(b'\n');
        if bytes.len() > 300 * 1024 {
            return Err(failed("Host response too large"));
        }
        let started = Instant::now();
        let budget = self.remaining.min(Duration::from_millis(250));
        let output = timeout(budget, async {
            self.stdin.write_all(&bytes).await.map_err(io_error)?;
            self.receive().await
        })
        .await
        .map_err(|_| failed("Code worker computation timed out"))??;
        self.remaining = self
            .remaining
            .checked_sub(started.elapsed())
            .ok_or_else(|| failed("Code worker computation budget exhausted"))?;
        Ok(output)
    }

    pub(super) async fn stop(&mut self) {
        let _ = self.process.start_kill();
        let _ = self.process.wait().await;
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn parent_reaps_a_worker_that_never_yields()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::process::ExitStatusExt;

    // Exercise the parent's deadline independently of Monty's cooperative VM timer.
    // Only shell builtins run, so there is no grandchild to outlive the test.
    let dir = tempfile::tempdir()?.keep();
    let scratch = Scratch(dir.clone());
    let mut process = Command::new("/bin/sh")
        .args(["-c", "echo '{\"kind\":\"ready\"}'; while :; do :; done"])
        .env_clear()
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut worker = Worker {
        stdin: process.stdin.take().ok_or("missing input")?,
        stdout: BufReader::new(process.stdout.take().ok_or("missing output")?),
        process,
        remaining: Duration::from_secs(1),
        _scratch: scratch,
    };
    let bound = Duration::from_secs(5);
    assert!(matches!(
        timeout(bound, worker.receive()).await??,
        Frame::Ready
    ));
    assert!(matches!(
        timeout(bound, worker.turn(Value::Null)).await?,
        Err(Error::UpstreamFailed(message)) if message == "Code worker computation timed out"
    ));
    assert!(worker.process.try_wait()?.is_none());
    timeout(bound, worker.stop()).await?;
    assert!(worker.process.id().is_none());
    assert_eq!(worker.process.try_wait()?.and_then(|s| s.signal()), Some(9));
    drop(worker);
    assert!(!dir.exists());
    Ok(())
}
