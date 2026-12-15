use legato_bridge_contract::{Gate, Key, State};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};

struct Bridge {
    child: Child,
    inbox: Receiver<String>,
    generation: u64,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Bridge {
    fn open(generation: u64, mode: &str) -> Self {
        let mut child = Command::new("node")
            .args(["tests/fixture.mjs", mode])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env_clear()
            .envs(std::env::vars_os().filter(|(key, _)| {
                matches!(
                    key.to_str(),
                    Some("PATH" | "Path" | "SystemRoot" | "SYSTEMROOT")
                )
            }))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("Node.js must be on PATH");
        let stream = child.stdout.take().unwrap();
        let (tx, inbox) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines() {
                if tx.send(line.expect("UTF-8 JSONL")).is_err() {
                    break;
                }
            }
        });
        let mut bridge = Self {
            child,
            inbox,
            generation,
        };
        bridge.send(json!({"type":"hello"}));
        let ready = bridge.read().expect("ready");
        assert_eq!(ready["type"], "ready");
        assert_eq!(ready["capabilities"], json!(["approval", "cancel"]));
        bridge
    }

    fn send(&mut self, mut message: Value) {
        message["v"] = json!(1);
        message["generation"] = json!(self.generation);
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    fn read(&self) -> Option<Value> {
        let line = match self.inbox.recv_timeout(Duration::from_secs(5)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("bridge timed out"),
        };
        let msg: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(msg["v"], 1);
        assert_eq!(msg["generation"], self.generation);
        Some(msg)
    }

    fn event(&self, kind: &str, attempt: &str) -> Value {
        let msg = self.read().expect("unexpected EOF");
        assert_eq!(msg["type"], kind);
        assert_eq!(msg["attempt"], attempt);
        msg
    }

    fn begin(&mut self, attempt: &str) -> (Key, Gate) {
        let text = format!("任务 {attempt}\n第二行 · 保留原文");
        self.send(json!({"type":"start","attempt":attempt,"text":text}));
        self.event("accepted", attempt);
        assert_eq!(self.event("delta", attempt)["text"], text);
        let ask = self.event("approval", attempt);
        assert_eq!(ask["operation"], "write-preview");
        let key = Key {
            generation: self.generation,
            attempt: attempt.into(),
            request: ask["request"].as_str().unwrap().into(),
        };
        let gate = Gate::new(key.clone());
        (key, gate)
    }

    fn answer(&mut self, gate: &mut Gate, key: &Key, allow: bool) -> bool {
        if !gate.reserve_answer(key) {
            return false;
        }
        self.send(
            json!({"type":"answer","attempt":key.attempt,"request":key.request,"allow":allow}),
        );
        true
    }

    fn verify_end(&self, key: &Key, gate: &mut Gate, status: &str, terminal: State) {
        let receipt = self.event("answered", &key.attempt);
        assert_eq!(receipt["request"], key.request);
        assert!(gate.acknowledge(key));
        assert_eq!(gate.state(), State::Acknowledged);
        assert_eq!(self.event("finished", &key.attempt)["status"], status);
        assert!(gate.finish(terminal));
        gate.disconnect();
        assert_eq!(gate.state(), terminal);
    }
}

#[test]
fn two_pending_jobs_share_request_id_and_resolve_in_reverse_order() {
    let mut bridge = Bridge::open(1, "ok");
    let (a, mut first) = bridge.begin("a");
    let (b, mut second) = bridge.begin("b");
    assert_eq!(a.request, b.request);
    assert!(!bridge.answer(&mut first, &b, true));
    assert!(bridge.answer(&mut second, &b, false));
    assert_eq!(first.state(), State::Waiting);
    assert!(bridge.answer(&mut first, &a, true));
    assert!(!bridge.answer(&mut first, &a, false));
    bridge.verify_end(&b, &mut second, "declined", State::Declined);
    bridge.verify_end(&a, &mut first, "completed", State::Completed);
}

#[test]
fn stopping_retires_the_question_before_terminal_confirmation() {
    let mut bridge = Bridge::open(2, "ok");
    let (key, mut gate) = bridge.begin("cancel");
    assert!(gate.stop());
    bridge.send(json!({"type":"cancel","attempt":key.attempt}));
    assert_eq!(gate.state(), State::Stopping);
    assert!(!bridge.answer(&mut gate, &key, true));
    assert_eq!(
        bridge.event("finished", &key.attempt)["status"],
        "cancelled"
    );
    assert!(gate.finish(State::Cancelled));
    assert!(!bridge.answer(&mut gate, &key, true));
}

#[test]
fn lost_receipt_does_not_replay_on_reconnect() {
    let mut old = Bridge::open(3, "disconnect");
    let (key, mut prior) = old.begin("attempt");
    assert!(old.answer(&mut prior, &key, true));
    assert!(old.read().is_none());
    assert!(old.child.wait().unwrap().success());
    prior.disconnect();
    assert_eq!(prior.state(), State::Unknown);
    assert!(!prior.reserve_answer(&key));
    // Deliberately reuse native IDs: the new connection must still reject old UI cards.
    let mut current = Bridge::open(4, "ok");
    let (new, mut next) = current.begin("attempt");
    assert!(!current.answer(&mut next, &key, true));
    assert!(current.answer(&mut next, &new, false));
    current.verify_end(&new, &mut next, "declined", State::Declined);
}

#[test]
fn receipt_and_terminal_result_are_distinct() {
    let key = Key {
        generation: 5,
        attempt: "test".into(),
        request: "q".into(),
    };
    let mut gate = Gate::new(key.clone());
    assert!(!gate.acknowledge(&key));
    assert!(!gate.reserve_answer(&Key {
        request: "wrong".into(),
        ..key.clone()
    }));
    assert!(gate.reserve_answer(&key));
    assert!(!gate.finish(State::Completed));
    assert!(gate.acknowledge(&key));
    assert!(!gate.acknowledge(&key));
    gate.disconnect();
    assert_eq!(gate.state(), State::Unknown);
}
