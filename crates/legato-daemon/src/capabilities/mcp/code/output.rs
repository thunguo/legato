//! Budget both JSON encodings. A preview is never passed off as a complete value.
use super::{CodeCall, Execution, McpHub, Result, code_schema, denied, failed};
use serde_json::{Value, json};
use std::collections::HashMap;

const KIB: usize = 1024;
#[derive(Default)]
pub(super) struct Output {
    pub(super) calls: u32,
    pub(super) bytes: u64,
    pub(super) truncated: bool,
    sources: HashMap<String, Source>,
}
struct Source {
    name: String,
    args: Value,
    ordinal: u32,
    decision: legato_protocol::PolicyDecision,
}
fn envelope(value: &Value, stdout: &str, stdout_bytes: usize, truncated: bool) -> Value {
    let payload = json!({"value":value,"stdout":stdout,"stdout_bytes":stdout_bytes,"stdout_kept_bytes":stdout.len(),"truncated":truncated});
    json!({"content":[{"type":"text","text":payload.to_string()}],"isError":false})
}
fn prefix(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max.min(text.len()))]
}
async fn store(hub: &McpHub, execution: &str, value: &Value, bytes: Vec<u8>) -> Result<String> {
    if !code_schema::allows_storage(value) {
        return Err(denied("Result cannot be retained. Filter at the source."));
    }
    let execution = execution.to_owned();
    hub.db
        .run_write(move |db| db.put_code_artifact(&execution, &bytes))
        .await
        .map_err(|_| failed("Artifact unavailable. Filter at the source."))
}
impl Output {
    fn charge(&mut self, len: usize) -> Result<()> {
        self.bytes += len as u64;
        if len > 4096 * KIB || self.bytes > 16 * 1024 * 1024 {
            return Err(failed("Code result budget exceeded. Filter at the source."));
        }
        Ok(())
    }
    pub(super) async fn intermediate(
        &mut self,
        hub: &McpHub,
        call: &CodeCall<'_>,
        name: String,
        args: Value,
        mut result: Value,
    ) -> Result<Value> {
        self.charge(result.to_string().len())?;
        if result["isError"] == true {
            return Err(failed("Upstream tool returned an error"));
        }
        let value = if let Some(v) = result.get_mut("structuredContent") {
            v.take()
        } else {
            let texts = result["content"]
                .as_array()
                .ok_or_else(|| failed("Missing tool content"))?;
            let mut parts = Vec::new();
            for t in texts {
                let text = t
                    .get("text")
                    .filter(|_| t["type"] == "text" && t["text"].is_string())
                    .ok_or_else(|| failed("Expected structured content or text only"))?;
                parts.push(text.clone());
            }
            if parts.len() == 1 {
                parts.remove(0)
            } else {
                Value::Array(parts)
            }
        };
        let bytes = value.to_string().into_bytes();
        if bytes.len() <= 256 * KIB {
            return Ok(value);
        }
        let size = bytes.len();
        let decision = call
            .authorized
            .get()
            .cloned()
            .ok_or_else(|| denied("Missing artifact authorization"))?;
        let id = store(hub, call.execution_id(), &value, bytes).await?;
        self.sources.insert(
            id.clone(),
            Source {
                name,
                args,
                ordinal: call.ordinal,
                decision,
            },
        );
        Ok(
            json!({"artifact":id,"size_bytes":size,"truncated":true,"encoding":"json","next_offset":0}),
        )
    }
    pub(super) async fn read(
        &mut self,
        hub: &McpHub,
        exec: &Execution,
        id: String,
        offset: usize,
    ) -> Result<Value> {
        let source = self
            .sources
            .get(&id)
            .ok_or_else(|| denied("Unknown artifact in this execution"))?;
        let target = exec
            .tools
            .get(&source.name)
            .ok_or_else(|| denied("Missing artifact source"))?;
        let call = CodeCall {
            execution: exec,
            tool: target,
            ordinal: source.ordinal,
            decision: Default::default(),
            authorized: Default::default(),
            risk: Default::default(),
        };
        call.revalidate(hub, &source.name, &source.args, &source.decision, None)
            .await?;
        let execution = exec.id.clone();
        let ordinal = source.ordinal;
        let (text, complete) = hub
            .db
            .run_write(move |db| db.read_code_page(&execution, &id, ordinal, offset))
            .await
            .map_err(|_| denied("Artifact expired, revoked or invalid byte offset"))?;
        self.charge(text.len())?;
        Ok(json!({"text":text,"next_offset":offset+text.len(),"complete":complete}))
    }
    pub(super) async fn finish(
        &mut self,
        hub: &McpHub,
        execution: &str,
        value: Value,
        stdout: String,
        stdout_bytes: usize,
    ) -> Result<Value> {
        if stdout_bytes > 64 * KIB || stdout_bytes < stdout.len() {
            return Err(failed("Invalid stdout budget"));
        }
        let mut preview = prefix(&stdout, 8 * KIB);
        let bytes = value.to_string().into_bytes();
        let oversized = bytes.len() > 16 * KIB
            || envelope(&value, "", stdout_bytes, false).to_string().len() > 32 * KIB;
        let value = if oversized {
            let size = bytes.len();
            let count = value.as_array().map(Vec::len);
            let id = store(hub, execution, &value, bytes).await?;
            json!({"artifact":id,"size_bytes":size,"count":count,"truncated":true,"scope":"retained for audit only; return a smaller summary"})
        } else {
            value
        };
        let payload = loop {
            self.truncated = oversized || preview.len() != stdout_bytes;
            let candidate = envelope(&value, preview, stdout_bytes, self.truncated);
            if candidate.to_string().len() <= 32 * KIB {
                break candidate;
            }
            if preview.is_empty() {
                return Err(failed("Code output envelope exceeded"));
            }
            preview = prefix(preview, preview.len() / 2);
        };
        Ok(payload)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_and_results_share_a_budget() -> Result<()> {
        let mut out = Output::default();
        for _ in 0..4 {
            out.charge(4096 * KIB)?;
        }
        assert!(out.charge(1).is_err());
        Ok(())
    }
}
