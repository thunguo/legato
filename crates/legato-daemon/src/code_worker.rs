//! Single-use Monty child. The parent owns authorization, deadlines and artifact storage.

use std::borrow::Cow;
use std::cell::Cell;
use std::io::{self, BufRead, Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use monty::{FunctionCall, MontyRun, RunProgress};
use monty_types::unstable::{self, MontyGraph, MontyNode, NodeId};
use monty_types::{
    CompileOptions, DateTimeSource, ExcType, MontyException, MontyObject, MontyUuid, ObjectRef,
    OsPolicy, PrintWriter, PrintWriterCallback, RandomStart, ResourceLimits, ResourceTracker,
    SleepMode,
};
use serde::ser::{Error as _, SerializeMap, SerializeSeq};
use serde::{Deserialize, Serialize, Serializer, de::DeserializeOwned};
use serde_json::Value;

const MAX_INPUT: u64 = 300 * 1024;
const MAX_OUTPUT: usize = 5 * 1024 * 1024;
const MAX_CODE: usize = 16 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 65_536;
const KEEP_PRINT: usize = 8 * 1024;
const MAX_PRINT: usize = 64 * 1024;
const INVALID_FRAME: &str = "invalid or oversized worker input";
const INVALID_CALL: &str = "invalid mcp.call or mcp.read arguments";
const INVALID_JSON: &str = "unsupported or oversized JSON value";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    value: Value,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Frame<'a> {
    Ready,
    Call {
        tool: &'a str,
        args: Json<'a>,
    },
    Read {
        id: &'a str,
        offset: u64,
    },
    Done {
        value: Json<'a>,
        stdout: &'a str,
        stdout_bytes: usize,
    },
    Error {
        message: &'static str,
    },
}

pub(super) fn run() -> ExitCode {
    // Only this process arms the allocator. Never print VM diagnostics or panic payloads.
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(|| {
        monty_alloc::set_hard_limit(Some(48 * 1024 * 1024)).map_err(|_| "allocator unavailable")?;
        send(Frame::Ready)?;
        execute(receive::<Request>()?.code)
    });
    let message = match result {
        Ok(Ok(())) => return ExitCode::SUCCESS,
        Ok(Err(message)) => message,
        Err(_) => "worker failed",
    };
    if send(Frame::Error { message }).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn receive<T: DeserializeOwned>() -> Result<T> {
    let mut line = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_INPUT)
        .read_until(b'\n', &mut line)
        .map_err(|_| INVALID_FRAME)?;
    if line.last() != Some(&b'\n') || line.trim_ascii_start().first() != Some(&b'{') {
        return Err(INVALID_FRAME);
    }
    serde_json::from_slice(&line).map_err(|_| INVALID_FRAME)
}

// Serialize into a bounded buffer before writing anything to the protocol pipe. This
// also bounds escaping and repeated references to the same large Python string.
struct Buffer(Vec<u8>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() >= MAX_OUTPUT - self.0.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn send(frame: Frame<'_>) -> Result<()> {
    let mut buffer = Buffer(Vec::new());
    serde_json::to_writer(&mut buffer, &frame).map_err(|_| INVALID_JSON)?;
    buffer.0.push(b'\n');
    let mut output = io::stdout().lock();
    output
        .write_all(&buffer.0)
        .and_then(|()| output.flush())
        .map_err(|_| "worker output failed")
}

fn execute(code: String) -> Result<()> {
    if code.len() > MAX_CODE {
        return Err("code size limit exceeded");
    }
    let runner = MontyRun::new(
        code,
        "script.py",
        vec!["mcp".into()],
        CompileOptions::default(),
    )
    .map_err(|_| "script compilation failed")?
    .with_os_policy(OsPolicy {
        datetime: DateTimeSource::CallHost,
        sleep: SleepMode::CallHost,
        random_start: RandomStart::CallHost,
        ..OsPolicy::default()
    });
    // Monty routes dotted host methods as FunctionCall with the receiver's UUID.
    // Only this instance can request a call or read. No dynamic attribute lookup.
    let class_id = MontyUuid::from_bytes(uuid::Uuid::new_v4().into_bytes());
    let mcp_id = MontyUuid::from_bytes(uuid::Uuid::new_v4().into_bytes());
    let mcp = MontyObject::class_instance(
        MontyObject::class_type("Mcp", class_id, true, false, []),
        mcp_id,
        [],
    );
    let limits = ResourceLimits::default()
        .max_turn_duration(Duration::from_millis(250))
        .max_feed_duration(Duration::from_secs(1))
        .max_memory(32 * 1024 * 1024);
    let mut printed = Printed::default();
    let mut step = runner.start(
        vec![mcp],
        ResourceTracker::new(limits),
        PrintWriter::Callback(&mut printed),
    );
    let mut suspensions = 0;
    loop {
        // A caught print exception cannot restore the budget or cause another call.
        if printed.bytes >= MAX_PRINT {
            return Err("print limit exceeded");
        }
        let nodes = Cell::new(MAX_NODES);
        match step.map_err(|err| match err.exc_type() {
            ExcType::TimeoutError => "execution time limit exceeded",
            ExcType::MemoryError => "memory limit exceeded",
            ExcType::RecursionError => "recursion limit exceeded",
            _ => "script execution failed",
        })? {
            RunProgress::Complete(value) => {
                return send(Frame::Done {
                    value: Json::new(value.as_ref(), &nodes),
                    stdout: &printed.text,
                    stdout_bytes: printed.bytes,
                });
            }
            RunProgress::FunctionCall(call) => {
                suspensions += 1;
                if suspensions > call.tracker().max_suspensions() {
                    return Err("suspension limit exceeded");
                }
                send(external_call(&call, mcp_id, &nodes)?)?;
                let reply = receive::<Reply>()?;
                step = call.resume(from_json(reply.value)?, PrintWriter::Callback(&mut printed));
            }
            RunProgress::OsCall(_) => return Err("OS access denied"),
            RunProgress::NameLookup(_) | RunProgress::ResolveFutures(_) => {
                return Err("unsupported host operation");
            }
        }
    }
}

fn external_call<'a>(
    call: &'a FunctionCall,
    mcp_id: MontyUuid,
    nodes: &'a Cell<usize>,
) -> Result<Frame<'a>> {
    if call.object_id != Some(mcp_id)
        || call.args.args().len() != 2
        || call.args.kwargs().len() != 0
    {
        return Err(INVALID_CALL);
    }
    let name = call
        .args
        .arg(0)
        .and_then(|arg| arg.as_str())
        .filter(|s| !s.is_empty())
        .ok_or(INVALID_CALL)?;
    let arg = call.args.arg(1).ok_or(INVALID_CALL)?;
    match call.function_name.as_str() {
        "call" if matches!(unstable::node(arg), MontyNode::Dict(_)) => Ok(Frame::Call {
            tool: name,
            args: Json::new(arg, nodes),
        }),
        "read" => Ok(Frame::Read {
            id: name,
            offset: arg
                .as_int()
                .and_then(|n| u64::try_from(n).ok())
                .ok_or(INVALID_CALL)?,
        }),
        _ => Err(INVALID_CALL),
    }
}

#[derive(Default)]
struct Printed {
    text: String,
    bytes: usize,
}

impl PrintWriterCallback for Printed {
    fn stdout_write(&mut self, output: Cow<'_, str>) -> std::result::Result<(), MontyException> {
        let start = self.bytes;
        self.bytes = start.saturating_add(output.len());
        if self.bytes >= MAX_PRINT {
            return Err(MontyException::new(ExcType::MemoryError, None));
        }
        // Use bytes emitted, so a split code point ends the prefix permanently.
        if start < KEEP_PRINT {
            self.text
                .push_str(&output[..output.floor_char_boundary(KEEP_PRINT - start)]);
        }
        Ok(())
    }

    fn stdout_push(&mut self, end: char) -> std::result::Result<(), MontyException> {
        self.stdout_write(Cow::Borrowed(end.encode_utf8(&mut [0; 4])))
    }
}

// Inspect actual graph nodes, never Python type names or repr. Count each visit,
// including repeated edges, without materializing an expanded tree.
struct Json<'a> {
    value: ObjectRef<'a>,
    depth: usize,
    remaining: &'a Cell<usize>,
}

impl<'a> Json<'a> {
    fn new(value: ObjectRef<'a>, remaining: &'a Cell<usize>) -> Self {
        Self {
            value,
            depth: 0,
            remaining,
        }
    }

    fn child(&self, id: NodeId) -> Self {
        Self {
            value: unstable::child(self.value, id),
            depth: self.depth + 1,
            remaining: self.remaining,
        }
    }
}

impl Serialize for Json<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        if self.depth > MAX_DEPTH || self.remaining.get() == 0 {
            return Err(S::Error::custom(INVALID_JSON));
        }
        self.remaining.set(self.remaining.get() - 1);
        match unstable::node(self.value) {
            MontyNode::None => serializer.serialize_unit(),
            MontyNode::Bool(v) => serializer.serialize_bool(*v),
            MontyNode::Int(v) => serializer.serialize_i64(*v),
            MontyNode::BigInt(v) => serializer
                .serialize_u64(u64::try_from(v).map_err(|_| S::Error::custom(INVALID_JSON))?),
            MontyNode::Float(v) if v.is_finite() => serializer.serialize_f64(*v),
            MontyNode::String(v) => serializer.serialize_str(v),
            MontyNode::List(ids) | MontyNode::Tuple(ids) => {
                let mut seq = serializer.serialize_seq(Some(ids.len()))?;
                for &id in ids {
                    seq.serialize_element(&self.child(id))?;
                }
                seq.end()
            }
            MontyNode::Dict(pairs) => {
                let mut map = serializer.serialize_map(Some(pairs.len()))?;
                for &(key, item) in pairs {
                    let key = unstable::child(self.value, key)
                        .as_str()
                        .ok_or_else(|| S::Error::custom(INVALID_JSON))?;
                    map.serialize_entry(key, &self.child(item))?;
                }
                map.end()
            }
            _ => Err(S::Error::custom(INVALID_JSON)),
        }
    }
}

fn from_json(value: Value) -> Result<MontyObject> {
    let mut graph = MontyGraph::new();
    let root = push_json(&mut graph, value, 0)?;
    unstable::object_from_graph(graph, root).map_err(|_| INVALID_JSON)
}

fn push_json(graph: &mut MontyGraph, value: Value, depth: usize) -> Result<NodeId> {
    if depth > MAX_DEPTH || graph.nodes().len() >= MAX_NODES {
        return Err(INVALID_JSON);
    }
    let node = match value {
        Value::Null => MontyNode::None,
        Value::Bool(v) => MontyNode::Bool(v),
        Value::Number(n) => {
            if let Some(v) = n.as_i64() {
                MontyNode::Int(v)
            } else if let Some(v) = n.as_u64() {
                MontyNode::BigInt(v.into())
            } else {
                MontyNode::Float(n.as_f64().ok_or(INVALID_JSON)?)
            }
        }
        Value::String(v) => MontyNode::String(v),
        Value::Array(items) => {
            let mut ids = Vec::new();
            for item in items {
                ids.push(push_json(graph, item, depth + 1)?);
            }
            MontyNode::List(ids)
        }
        Value::Object(items) => {
            let mut pairs = Vec::new();
            for (key, item) in items {
                let key = graph.push(MontyNode::String(key));
                pairs.push((key, push_json(graph, item, depth + 1)?));
            }
            MontyNode::Dict(pairs)
        }
    };
    if graph.nodes().len() >= MAX_NODES {
        return Err(INVALID_JSON);
    }
    Ok(graph.push(node))
}
