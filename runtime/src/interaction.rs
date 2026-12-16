//! Shared inbox format. Only presentation data crosses the client boundary.
//! Native request IDs and response encoders live on the owning connection.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum InteractionKind {
    Input,
    Project,
    Confirmation,
    Form,
}

pub(crate) struct InteractionRequest {
    pub kind: InteractionKind,
    pub blocking: bool,
    pub fields: Vec<Value>,
}
impl InteractionRequest {
    pub fn new(kind: InteractionKind, blocking: bool, mut fields: Vec<Value>) -> Result<Self> {
        ensure!(!fields.is_empty() && fields.len() <= 64, "问题数量无效");
        let f = &mut fields[0];
        f["version"] = json!(1);
        f["interaction"] = json!(match kind {
            InteractionKind::Input => "input",
            InteractionKind::Project => "project",
            InteractionKind::Confirmation => "confirmation",
            InteractionKind::Form => "form",
        });
        f["blocking"] = json!(blocking);
        Ok(Self {
            kind,
            blocking,
            fields,
        })
    }
    pub fn is_external(&self) -> bool {
        matches!(
            self.kind,
            InteractionKind::Confirmation | InteractionKind::Form
        )
    }
    pub fn register(&self, ctx: &mut crate::adapter::ContextRun<'_>, key: &str) -> Result<i64> {
        ctx.db.ask(ctx.job.id, key, &self.fields)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum InteractionState {
    Pending,
    Submitted,
    Forwarded,
    Closed,
    Expired,
}
impl InteractionState {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "pending" => Self::Pending,
            "submitted" => Self::Submitted,
            "forwarded" => Self::Forwarded,
            "closed" => Self::Closed,
            "expired" => Self::Expired,
            _ => anyhow::bail!("未知交互状态"),
        })
    }
}

pub(crate) enum InteractionResponse {
    Accept(Value),
    Decline,
    Cancel,
}
impl InteractionResponse {
    pub fn validate(fields: &[Value], raw: &Value) -> Result<Self> {
        let head = &fields[0];
        ensure!(
            head["version"] == 1
                && raw
                    .as_object()
                    .is_some_and(|o| o.len() == 2 && o.contains_key("content")),
            "请使用当前请求的操作按钮或结构化答复"
        );
        let content = &raw["content"];
        match raw["action"].as_str() {
            Some("decline") if content.is_null() => Ok(Self::Decline),
            Some("cancel") if content.is_null() => Ok(Self::Cancel),
            Some("accept") => {
                let values = content.as_object().context("确认内容必须是对象")?;
                let inputs = if head["interaction"] == "form" {
                    fields
                } else {
                    &[]
                };
                ensure!(
                    values
                        .keys()
                        .all(|key| inputs.iter().any(|f| f["id"] == *key)),
                    "表单包含未知字段"
                );
                for f in inputs {
                    let Some(v) = values.get(f["id"].as_str().context("字段无效")?) else {
                        ensure!(f["required"] != true, "请填写所有必填项");
                        continue;
                    };
                    let valid = match f["type"].as_str() {
                        Some("boolean") => v.is_boolean(),
                        Some("integer" | "number") => v.as_f64().is_some_and(|n| {
                            n.is_finite()
                                && (f["type"] != "integer"
                                    || (v.is_i64() && n.abs() <= 9007199254740991.0))
                                && f["minimum"].as_f64().is_none_or(|x| n >= x)
                                && f["maximum"].as_f64().is_none_or(|x| n <= x)
                        }),
                        Some("string") => v.as_str().is_some_and(|s| {
                            let len = s.chars().count() as u64;
                            len >= f["minLength"].as_u64().unwrap_or(0)
                                && len <= f["maxLength"].as_u64().unwrap_or(8192).min(8192)
                                && f["options"]
                                    .as_array()
                                    .is_none_or(|opts| opts.iter().any(|o| o["label"] == *v))
                        }),
                        _ => false,
                    };
                    ensure!(valid, "请检查输入类型、选项及范围");
                }
                Ok(Self::Accept(content.clone()))
            }
            _ => anyhow::bail!("操作或回答格式无效"),
        }
    }
    pub fn value(self) -> Value {
        match self {
            Self::Accept(value) => json!({"action":"accept","content":value}),
            Self::Decline => json!({"action":"decline","content":null}),
            Self::Cancel => json!({"action":"cancel","content":null}),
        }
    }
}

pub(crate) fn recalculate(db: &Connection, turn: i64) -> Result<()> {
    db.execute("UPDATE turns SET state=CASE WHEN EXISTS(SELECT 1 FROM questions
        WHERE turn=?1 AND state IN ('pending','submitted') AND coalesce(json_extract(fields,'$[0].blocking'),1))
        THEN 'waiting' ELSE 'running' END WHERE id=?1 AND state IN ('running','waiting')",[turn])?;
    Ok(())
}

pub(crate) fn expire(db: &Connection, turn: i64, id: Option<i64>) -> Result<()> {
    db.execute(
        "UPDATE questions SET state='expired',answer=NULL WHERE turn=?1 AND (?2 IS NULL OR id=?2)
        AND state IN ('pending','submitted')",
        params![turn, id],
    )?;
    recalculate(db, turn)
}

pub(crate) fn activity(
    db: &Connection,
    turn: i64,
    id: Option<i64>,
    phase: &str,
    label: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO events(turn,kind,data) VALUES(?,'interaction',?)",
        params![turn, json!({"request":id,"phase":phase,"label":label})],
    )?;
    Ok(())
}
