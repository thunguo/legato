use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, sync_channel},
    time::Duration,
};

const MAX_FRAME: usize = 16 * 1024 * 1024;
pub(crate) const CHANNEL_CAPACITY: usize = 32;
pub struct Process {
    child: Child,
    rx: Receiver<Result<Value>>,
    queued: std::collections::VecDeque<Value>,
}

fn frame(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut bytes = Vec::new();
    let n = reader
        .take((MAX_FRAME + 1) as u64)
        .read_until(b'\n', &mut bytes)?;
    if n == 0 {
        return Ok(None);
    }
    ensure!(
        n <= MAX_FRAME && bytes.ends_with(b"\n"),
        "协议帧超限或不完整"
    );
    Ok(Some(
        serde_json::from_slice(&bytes).context("子进程返回了无效 JSON")?,
    ))
}

impl Process {
    pub fn start(cmd: &mut Command) -> Result<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("无法启动工具进程")?;
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = sync_channel(CHANNEL_CAPACITY);
        std::thread::spawn(move || {
            loop {
                match frame(&mut reader) {
                    Ok(Some(msg)) => {
                        if tx.send(Ok(msg)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            rx,
            queued: Default::default(),
        })
    }
    pub fn send(&mut self, msg: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&msg)?;
        ensure!(
            bytes.len() < MAX_FRAME,
            "输入超过本地进程帧限制，已停止派发"
        );
        bytes.push(b'\n');
        let input = self.child.stdin.as_mut().context("子进程输入已关闭")?;
        input.write_all(&bytes)?;
        input.flush()?;
        Ok(())
    }
    pub fn poll(&mut self, timeout: Duration) -> Result<Option<Value>> {
        if let Some(v) = self.queued.pop_front() {
            return Ok(Some(v));
        }
        self.poll_new(timeout)
    }
    pub fn while_waiting(&mut self, key: &str) -> Result<()> {
        if let Some(m) = self.poll_new(Duration::from_millis(100))? {
            ensure!(
                !(m["method"] == "serverRequest/resolved"
                    && serde_json::to_string(&m["params"]["requestId"])? == key)
                    && m["method"] != "turn/completed"
                    && m["type"] != "done"
                    && m["type"] != "error"
                    && m["type"] != "withdrawn",
                "原生问题已撤回或当前轮次已结束"
            );
            ensure!(self.queued.len() < 64, "等待用户时积压的事件过多");
            self.queued.push_back(m);
        }
        Ok(())
    }
    fn poll_new(&self, timeout: Duration) -> Result<Option<Value>> {
        match self.rx.recv_timeout(timeout) {
            Ok(v) => v.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!("原生进程提前退出"),
        }
    }
    pub fn alive(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_none())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        for _ in 0..20 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
