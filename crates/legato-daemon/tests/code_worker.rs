//! Exercise the real child protocol with synthetic host replies only.

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::time::timeout;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
const WAIT: Duration = Duration::from_secs(5);

struct Worker {
    child: Child,
    output: BufReader<ChildStdout>,
    _dir: tempfile::TempDir,
}

impl Worker {
    async fn start() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let mut child = Command::new(env!("CARGO_BIN_EXE_legatod"))
            .arg("--code-worker")
            .env_clear()
            .current_dir(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let output = BufReader::new(child.stdout.take().ok_or("missing stdout")?);
        let mut worker = Self {
            child,
            output,
            _dir: dir,
        };
        // Concurrent first launches of a freshly linked debug binary can be slow on macOS.
        let ready = worker.read_frame(Duration::from_secs(30)).await?;
        assert_eq!(ready, json!({"kind":"ready"}));
        Ok(worker)
    }

    async fn write(&mut self, bytes: &[u8]) -> Result {
        let input = self.child.stdin.as_mut().ok_or("missing stdin")?;
        timeout(WAIT, input.write_all(bytes)).await??;
        Ok(())
    }

    async fn send(&mut self, frame: Value) -> Result {
        let mut line = serde_json::to_vec(&frame)?;
        line.push(b'\n');
        self.write(&line).await
    }

    async fn next(&mut self) -> Result<Value> {
        self.read_frame(WAIT).await
    }

    async fn read_frame(&mut self, budget: Duration) -> Result<Value> {
        let mut line = Vec::new();
        timeout(budget, self.output.read_until(b'\n', &mut line))
            .await
            .map_err(|_| format!("worker frame timed out after {budget:?}"))??;
        assert_eq!(line.last(), Some(&b'\n'));
        assert!(line.len() <= 5 * 1024 * 1024);
        Ok(serde_json::from_slice(&line)?)
    }

    async fn finish(mut self) -> Result<Value> {
        let frame = self.next().await?;
        let output = timeout(WAIT, self.child.wait_with_output()).await??;
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(self.output.fill_buf().await?.is_empty());
        Ok(frame)
    }
}

async fn run(code: &str) -> Result<Value> {
    let mut worker = Worker::start().await?;
    worker.send(json!({"code":code})).await?;
    worker.finish().await
}

fn assert_error(frame: &Value) {
    assert_eq!(frame["kind"], "error", "{frame}");
    assert!(
        frame["message"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() < 128)
    );
    assert!(!frame.to_string().contains("SECRET"));
    assert_eq!(frame.as_object().map(|o| o.len()), Some(2));
}

#[tokio::test]
async fn dotted_calls_resume_in_order_without_replay() -> Result {
    let mut worker = Worker::start().await?;
    worker
        .send(json!({"code": r#"
print('before')
rows = mcp.call('tracker__list', {'open': True, 'ids': [1, None, -2.5]})
print(rows['tag'])
page = mcp.read(rows['id'], 0)
count = sum(1 for x in page if x['owner'] == 'member0')
reply = mcp.call('tracker__next', {'count': count})
[rows['tag'], count, reply]
"#}))
        .await?;
    assert_eq!(
        worker.next().await?,
        json!({"kind":"call", "tool":"tracker__list", "args":{"open":true, "ids":[1,null,-2.5]}})
    );
    worker
        .send(json!({"value":{"tag":"🐝", "id":"opaque"}}))
        .await?;
    assert_eq!(
        worker.next().await?,
        json!({"kind":"read","id":"opaque","offset":0})
    );
    worker
        .send(json!({"value":[{"owner":"member0"},{"owner":"member1"}]}))
        .await?;
    assert_eq!(
        worker.next().await?,
        json!({"kind":"call", "tool":"tracker__next", "args":{"count":1}})
    );
    let reply = json!({"list":[true,false,null, -4, 1.25, u64::MAX, "\n\"🦀"], "empty":{}});
    worker.send(json!({"value": reply})).await?;
    assert_eq!(
        worker.finish().await?,
        json!({"kind":"done","value":["🐝",1,reply],"stdout":"before\n🐝\n","stdout_bytes":12})
    );
    Ok(())
}

#[tokio::test]
async fn cpu_limit_interrupts_busy_loop() -> Result {
    let frame = run("while True: pass").await?;
    assert_error(&frame);
    assert_eq!(frame["message"], "execution time limit exceeded");
    Ok(())
}

#[tokio::test]
async fn memory_limit_stops_worker() -> Result {
    let frame = run("len('x' * 100000000)").await?;
    assert_error(&frame);
    assert_eq!(frame["message"], "memory limit exceeded");
    Ok(())
}

#[tokio::test]
async fn hard_limit_covers_monty_result_export() -> Result {
    // The string fits in the VM, but copying it to Monty's result graph crosses 48 MiB.
    let mut worker = Worker::start().await?;
    worker.send(json!({"code":"'x' * 26500000"})).await?;
    let status = timeout(WAIT, worker.child.wait()).await??;
    assert_eq!(status.code(), Some(monty_types::OOM_EXIT_CODE));
    assert!(worker.output.fill_buf().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn rejects_os_calls_even_inside_try_and_disallows_other_hosts() -> Result {
    for code in [
        "try:\n    open('SECRET').read()\nexcept Exception:\n    pass\n42",
        "import os\nos.environ.get('SECRET')",
        "import time\ntime.time()",
        "import time\ntime.sleep(1)",
        "import random\nrandom.random()",
    ] {
        let frame = run(code).await?;
        assert_error(&frame);
        assert_eq!(frame["message"], "OS access denied", "{code}");
    }
    for code in [
        "import socket",
        "SECRET()",
        "mcp.other('SECRET', {})",
        "type(mcp).call('SECRET', {})",
        "mcp('SECRET', {})",
        "getattr(mcp, 'call')('SECRET', {})",
        "mcp.call('SECRET', [])",
        "mcp.call('SECRET', {}, another=True)",
        "mcp.read('SECRET', -1)",
        "mcp.read('SECRET', True)",
        "raise ValueError('SECRET')",
        "print('SECRET')\n1/0",
        "SECRET = (",
    ] {
        assert_error(&run(code).await?);
    }
    Ok(())
}

#[tokio::test]
async fn resuming_a_call_never_grants_host_access() -> Result {
    for expression in [
        "open('marker').read()",
        "import os\nos.environ.get('LEGATO_TEST_MARKER')",
        "import socket",
    ] {
        let mut worker = Worker::start().await?;
        std::fs::write(worker._dir.path().join("marker"), "SECRET")?;
        let code = format!("mcp.call('tracker__list', {{}})\n{expression}");
        worker.send(json!({"code":code})).await?;
        assert_eq!(worker.next().await?["kind"], "call");
        worker.send(json!({"value":42})).await?;
        assert_error(&worker.finish().await?);
    }
    Ok(())
}

#[tokio::test]
async fn print_is_a_bounded_utf8_prefix_across_suspensions() -> Result {
    let mut worker = Worker::start().await?;
    worker
        .send(json!({"code":r#"
print('a' * 8191, end='')
print('🐝', end='')
x = mcp.call('demo', {})
print('x')
x
"#}))
        .await?;
    assert_eq!(
        worker.next().await?,
        json!({"kind":"call","tool":"demo","args":{}})
    );
    worker.send(json!({"value":null})).await?;
    assert_eq!(
        worker.finish().await?,
        json!({"kind":"done","value":null,"stdout":"a".repeat(8191),"stdout_bytes":8197})
    );
    let frame =
        run("try:\n    print('x' * 65535)\nexcept Exception:\n    pass\nmcp.call('SECRET', {})")
            .await?;
    assert_error(&frame);
    assert_eq!(frame["message"], "print limit exceeded");
    Ok(())
}

#[tokio::test]
async fn rejects_lossy_unbounded_and_non_json_results_before_writing() -> Result {
    for code in [
        "{1:'SECRET'}",
        "mcp.call('SECRET', {'data': b'bytes'})",
        "float('nan')",
        "2**100",
        "mcp.call",
        "a = []\na.append(a)\na",
        "a = 1\nfor i in range(34):\n    a = [a]\na",
        "a = 1\nfor i in range(17):\n    a = [a, a]\na",
        "['\\n' * 1024] * 3000",
    ] {
        assert_error(&run(code).await?);
    }
    let frame = run("'z' * 100000").await?;
    assert_eq!(frame["kind"], "done");
    assert_eq!(frame["value"].as_str().map(str::len), Some(100000));
    Ok(())
}

#[tokio::test]
async fn malformed_oversized_and_incomplete_input_fail_closed() -> Result {
    for bytes in [
        b"{SECRET}\n".to_vec(),
        b"{\"code\":\"SECRET\"}".to_vec(),
        b"{\"code\":\"42\",\"extra\":\"SECRET\"}\n".to_vec(),
        b"[\"42\"]\n".to_vec(),
        b"{\"value\":\"SECRET\"}\n".to_vec(),
    ] {
        let mut worker = Worker::start().await?;
        worker.write(&bytes).await?;
        drop(worker.child.stdin.take());
        assert_error(&worker.finish().await?);
    }
    let mut worker = Worker::start().await?;
    worker.write(&vec![b' '; 300 * 1024]).await?;
    assert_error(&worker.finish().await?);
    assert_error(&run(&"a".repeat(16 * 1024 + 1)).await?);
    Ok(())
}

#[tokio::test]
async fn rejects_bad_responses_instead_of_executing_more_source() -> Result {
    let mut deep = json!(1);
    for _ in 0..34 {
        deep = json!([deep]);
    }
    for reply in [
        json!({"code":"'SECRET'"}),
        json!({"value":deep}),
        json!({"value":vec![0; 70_000]}),
    ] {
        let mut worker = Worker::start().await?;
        worker.send(json!({"code":"mcp.call('demo', {})"})).await?;
        assert_eq!(worker.next().await?["kind"], "call");
        worker.send(reply).await?;
        assert_error(&worker.finish().await?);
    }
    Ok(())
}
