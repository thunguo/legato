use std::borrow::Cow;

use legato_protocol::{ErrorCode, RpcError};
use serde::Deserializer;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

use super::pending::{CallMode, Pending};

pub(super) fn decode(bytes: &[u8], mode: CallMode) -> Result<Value, RpcError> {
    if bytes.len() > mode.limit() {
        return Err(mode.too_large());
    }
    // Keep serde_json's recursion limit for normal calls. Check the tighter
    // child bound before constructing a Value, including for escaped strings.
    if mode == CallMode::Code {
        let (mut depth, mut quoted, mut escaped) = (0_u32, false, false);
        // Count each container and comma before dense arrays can expand
        // into millions of heap-allocated Values. Match the storage budget.
        let mut nodes = 0;
        for byte in bytes {
            match byte {
                _ if escaped => escaped = false,
                b'\\' if quoted => escaped = true,
                b'"' => quoted = !quoted,
                b'[' | b'{' if !quoted => {
                    nodes += 1;
                    depth += 1;
                    if depth > 32 {
                        return Err(RpcError::new(
                            ErrorCode::AgentExecutionFailed,
                            "MCP response exceeds JSON depth limit",
                        )
                        .retryable(false));
                    }
                }
                b',' if !quoted => nodes += 1,
                b']' | b'}' if !quoted => depth = depth.saturating_sub(1),
                _ => {}
            }
            if nodes > 131_072 {
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    "MCP response exceeds JSON element limit",
                )
                .retryable(false));
            }
        }
    }
    serde_json::from_slice(bytes).map_err(|err| {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("invalid MCP JSON response: {err}"),
        )
    })
}

// Only inspect top-level keys. A nested id, progress token or reverse request
// with the same id cannot consume an outstanding response. IgnoredAny skips a
// result that precedes its id without allocating the corresponding Value tree.
#[derive(Default)]
struct Envelope {
    id: Option<i64>,
    response: bool,
    method: bool,
}

impl<'de> Visitor<'de> for &mut Envelope {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON-RPC object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut id = None;
        while let Some(key) = map.next_key::<String>()? {
            // The next key confirms the preceding number was delimited. An
            // incomplete prefix ending in `"id":1` could still mean id 123.
            self.id = id;
            match key.as_str() {
                "id" => id = Some(map.next_value()?),
                "method" => {
                    self.method = true;
                    break;
                }
                _ => {
                    self.response |= matches!(key.as_str(), "result" | "error");
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        self.id = id;
        Ok(())
    }
}

fn response_id(bytes: &[u8]) -> Option<i64> {
    let mut envelope = Envelope::default();
    // Also used at the byte boundary where the last field is incomplete.
    // This is routing information only. Never accept a prefix as a result.
    let _ = serde_json::Deserializer::from_slice(bytes).deserialize_map(&mut envelope);
    envelope
        .id
        .filter(|_| envelope.response && !envelope.method)
}

/// Deliver responses directly. Return notifications and reverse requests to
/// the transport for its own callback/reply path.
pub(super) fn shared_message(pending: &Pending, bytes: &[u8], frame_len: usize) -> Option<Value> {
    if let Some(id) = response_id(bytes) {
        let mode = pending.mode(id)?;
        let result = if frame_len > mode.limit() {
            Err(mode.too_large())
        } else {
            decode(bytes, mode)
        };
        pending.respond(id, result);
        return None;
    }
    decode(bytes, CallMode::Normal)
        .ok()
        .filter(|v| v.get("method").is_some())
}

#[derive(Default)]
pub(super) struct SseEvent<'a> {
    pub(super) endpoint: bool,
    pub(super) data: Cow<'a, [u8]>,
}

impl<'a> SseEvent<'a> {
    pub(super) fn parse(raw: &'a [u8]) -> Self {
        let mut event = Self::default();
        let mut first = true;
        for line in raw.split(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if let Some(name) = line.strip_prefix(b"event:") {
                event.endpoint = name.trim_ascii() == b"endpoint";
            } else if let Some(data) = line.strip_prefix(b"data:") {
                let data = data.strip_prefix(b" ").unwrap_or(data);
                if first {
                    // Single-line events, including incomplete ones examined
                    // at a size boundary, need no second payload allocation.
                    event.data = Cow::Borrowed(data);
                    first = false;
                } else {
                    let joined = event.data.to_mut();
                    joined.push(b'\n');
                    joined.extend_from_slice(data);
                }
            }
        }
        event
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Framing {
    Stdio,
    Sse,
}

/// Feed one newline-inclusive line fragment at a time. Keep at most one
/// incomplete line/event and drain rejected frames without storing their tail.
pub(super) struct Frames<'a> {
    framing: Framing,
    pending: Option<&'a Pending>,
    bytes: Vec<u8>,
    nonempty: bool,
    discarding: bool,
}

impl<'a> Frames<'a> {
    pub(super) fn new(framing: Framing, pending: Option<&'a Pending>) -> Self {
        Self {
            framing,
            pending,
            bytes: Vec::new(),
            nonempty: false,
            discarding: false,
        }
    }

    pub(super) fn push(&mut self, fragment: &[u8]) -> Option<Vec<u8>> {
        let newline = fragment.ends_with(b"\n");
        let end = newline
            && (self.framing == Framing::Stdio
                || (!self.nonempty && matches!(fragment, b"\n" | b"\r\n")));
        self.nonempty = !newline && (self.nonempty || fragment != b"\r");
        let data = if end {
            fragment.strip_suffix(b"\n").unwrap_or(fragment)
        } else {
            fragment
        };
        if !self.discarding {
            self.append(data);
        }
        if !end {
            return None;
        }
        if std::mem::take(&mut self.discarding) {
            return None;
        }
        Some(std::mem::take(&mut self.bytes))
    }

    fn append(&mut self, mut data: &[u8]) {
        // A dedicated HTTP response is already metered cumulatively by the
        // body reader. Shared streams have no per-connection code quota.
        if let Some(pending) = self.pending {
            for mode in [CallMode::Code, CallMode::Normal] {
                let Some(left) = mode.limit().checked_sub(self.bytes.len()) else {
                    continue;
                };
                if data.len() <= left {
                    break;
                }
                self.bytes.extend_from_slice(&data[..left]);
                data = &data[left..];
                let id = match self.framing {
                    Framing::Stdio => response_id(&self.bytes),
                    Framing::Sse => response_id(&SseEvent::parse(&self.bytes).data),
                };
                // If the id follows the payload, defer attribution to the
                // complete envelope under the shared hard ceiling.
                if mode == CallMode::Normal
                    || id.is_some_and(|id| pending.mode(id) != Some(CallMode::Normal))
                {
                    if let Some(id) = id {
                        pending.respond(id, Err(mode.too_large()));
                    }
                    self.bytes = Vec::new();
                    self.discarding = true;
                    return;
                }
            }
        }
        self.bytes.extend_from_slice(data);
    }
}
