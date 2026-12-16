//! Decode only the subset we can render and validate without losing constraints.
use crate::interaction::{InteractionKind, InteractionRequest};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

fn text(v: &Value) -> Result<&str> {
    let s = v
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 2048)
        .context("请求说明无效")?;
    ensure!(
        !s.chars().any(|c| (c.is_control() && c != '\n' && c != '\t')
            || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        "请求说明含控制字符"
    );
    Ok(s)
}

fn sensitive(value: &Value) -> bool {
    let s = value.to_string().to_lowercase();
    let simple = s.replace(['_', '-', ' '], "");
    [
        "password",
        "passcode",
        "passwd",
        "privatekey",
        "secret",
        "credential",
        "apikey",
        "accesstoken",
        "refreshtoken",
        "bearer",
        "验证码",
        "密码",
        "密钥",
        "凭证",
        "口令",
        "令牌",
        "token",
        "onetimecode",
        "安全码",
    ]
    .iter()
    .any(|needle| simple.contains(needle))
}

fn names(id: &str) -> Result<()> {
    text(&json!(id))?;
    ensure!(
        !id.trim().is_empty()
            && id.len() <= 160
            && !id.chars().any(char::is_control)
            && !matches!(id, "__proto__" | "prototype" | "constructor"),
        "字段名无效"
    );
    Ok(())
}
fn allowed(v: &Value, keys: &[&str]) -> Result<()> {
    ensure!(
        v.as_object()
            .is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str()))),
        "不支持的表单约束"
    );
    Ok(())
}

pub(super) fn mcp(a: &Value) -> Result<InteractionRequest> {
    ensure!(a["mode"] == "form", "当前不支持这种授权");
    let schema = &a["requestedSchema"];
    let message = text(&a["message"])?;
    let source = text(&a["serverName"])?;
    ensure!(
        !sensitive(schema)
            && !sensitive(&a["message"])
            && !sensitive(&a["serverName"])
            && a.get("isSecret").is_none_or(|v| v == false),
        "当前不支持敏感输入"
    );
    ensure!(
        source.len() <= 128
            && source
                .chars()
                .all(|c| c.is_alphanumeric() || "._-".contains(c)),
        "无效来源"
    );
    allowed(
        schema,
        &[
            "type",
            "properties",
            "required",
            "title",
            "description",
            "additionalProperties",
            "$schema",
        ],
    )?;
    ensure!(
        schema["type"] == "object"
            && schema
                .get("additionalProperties")
                .is_none_or(|v| v == false),
        "表单格式无效"
    );
    let props = schema["properties"].as_object().context("缺少表单定义")?;
    ensure!(props.len() <= 64, "表单字段过多");
    let required = match schema.get("required") {
        None => &[][..],
        Some(r) => r.as_array().context("必填约束无效")?.as_slice(),
    };
    ensure!(
        required
            .iter()
            .all(|v| v.as_str().is_some_and(|k| props.contains_key(k))),
        "必填字段不存在"
    );
    let mut fields = Vec::new();
    for (id, spec) in props {
        names(id)?;
        let title = spec.get("title").map(text).transpose()?.unwrap_or(id);
        let mut f = json!({"id":id,"question":title,"required":required.iter().any(|k|k==id),"type":spec["type"],"multi":false,"free":false});
        if let Some(d) = spec.get("description") {
            f["description"] = json!(text(d)?);
        }
        let mut keys = vec!["type", "title", "description"];
        match spec["type"].as_str() {
            Some("string") => {
                keys.extend(["minLength", "maxLength", "enum"]);
                for k in ["minLength", "maxLength"] {
                    if let Some(n) = spec.get(k) {
                        ensure!(n.as_u64().is_some(), "长度约束无效");
                        f[k] = n.clone();
                    }
                }
                ensure!(
                    f["minLength"].as_u64().unwrap_or(0)
                        <= f["maxLength"].as_u64().unwrap_or(8192).min(8192),
                    "范围无效"
                );
                if let Some(v) = spec.get("enum") {
                    let opts = v
                        .as_array()
                        .filter(|a| !a.is_empty() && a.len() <= 64)
                        .context("选项无效")?;
                    f["options"] = json!(
                        opts.iter()
                            .map(|o| Ok(json!({"label":text(o)?})))
                            .collect::<Result<Vec<_>>>()?
                    );
                }
            }
            Some("integer" | "number") => {
                keys.extend(["minimum", "maximum"]);
                for k in ["minimum", "maximum"] {
                    if let Some(n) = spec.get(k) {
                        ensure!(n.is_number(), "范围无效");
                        f[k] = n.clone();
                    }
                }
                ensure!(
                    f["minimum"].as_f64().unwrap_or(f64::MIN)
                        <= f["maximum"].as_f64().unwrap_or(f64::MAX),
                    "范围无效"
                );
            }
            Some("boolean") => {}
            _ => anyhow::bail!("不支持该字段类型"),
        }
        allowed(spec, &keys)?;
        fields.push(f);
    }
    let kind = if fields.is_empty() {
        fields.push(json!({"id":"confirm","question":message,"multi":false,"free":false}));
        InteractionKind::Confirmation
    } else {
        InteractionKind::Form
    };
    fields[0]["source"] = json!(source);
    fields[0]["message"] = json!(message);
    // Identify the target only for the known Computer Use confirmation phrase.
    // Never retain the rest of _meta, tool parameters or model arguments.
    if source == "cua_repl" && a["_meta"]["connector_name"] == "Computer Use" {
        fields[0]["computerUse"] = json!(true);
        if let Some(target) = message
            .strip_prefix("Allow Computer Use to use \"")
            .and_then(|s| s.strip_suffix("\"?"))
            .filter(|s| !s.is_empty() && s.len() < 128 && !s.contains(['"', '\n', '\t']))
        {
            fields[0]["target"] = json!(target);
        }
    }
    InteractionRequest::new(kind, true, fields)
}

pub(super) fn input(a: &Value) -> Result<InteractionRequest> {
    let mut fields = Vec::new();
    let questions = a["questions"].as_array().context("提问格式无效")?;
    ensure!(
        a.get("isBlocking").is_none_or(Value::is_boolean),
        "阻塞标记无效"
    );
    ensure!(
        a.get("isSecret").is_none_or(|v| v == false) && questions.len() <= 64,
        "不支持该提问"
    );
    let mut ids = std::collections::HashSet::new();
    for q in questions {
        ensure!(
            q.get("isSecret").is_none_or(|v| v == false)
                && !sensitive(&q["question"])
                && !sensitive(&q["options"])
                && !sensitive(&q["id"])
                && !sensitive(&q["header"]),
            "当前不支持敏感提问"
        );
        let id = text(&q["id"])?;
        ensure!(ids.insert(id), "问题编号重复");
        names(id)?;
        let mut opts = Vec::new();
        if !q["options"].is_null() {
            let options = q["options"].as_array().context("提问选项无效")?;
            ensure!(options.len() <= 64, "提问选项过多");
            for o in options {
                let description = if o["description"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    text(&o["description"])?
                } else {
                    ""
                };
                opts.push(json!({"label":text(&o["label"])?,"description":description}));
            }
        }
        fields.push(json!({"id":id,"question":text(&q["question"])?,"options":opts,"multi":false,"free":q["isOther"]==true || opts.is_empty()}));
    }
    InteractionRequest::new(
        InteractionKind::Input,
        a["isBlocking"].as_bool().unwrap_or(true),
        fields,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::InteractionResponse;
    fn payload(schema: Value) -> Value {
        json!({"serverName":"cua_repl","mode":"form","message":"Allow Computer Use to use \"Example\"?","requestedSchema":schema,
            "_meta":{"connector_name":"Computer Use","tool_params":{"omit":"TEST-META"}}})
    }
    #[test]
    fn confirmation_validates_empty_object_and_omits_native_metadata() {
        let req = mcp(&payload(json!({"type":"object","properties":{}}))).unwrap();
        assert_eq!(req.kind, InteractionKind::Confirmation);
        assert_eq!(req.fields[0]["target"], "Example");
        assert!(!json!(req.fields).to_string().contains("TEST-META"));
        for (action, content) in [
            ("accept", json!({})),
            ("decline", Value::Null),
            ("cancel", Value::Null),
        ] {
            let reply = json!({"action":action,"content":content});
            assert_eq!(
                InteractionResponse::validate(&req.fields, &reply)
                    .unwrap()
                    .value(),
                reply
            );
        }
        for invalid in [
            json!({"action":"accept"}),
            json!({"action":"accept","content":null}),
            json!({"action":"accept","content":{"persist":true}}),
            json!({"action":"decline","content":{}}),
        ] {
            assert!(InteractionResponse::validate(&req.fields, &invalid).is_err());
        }
    }
    #[test]
    fn form_preserves_types_and_constraints() {
        let req=mcp(&payload(json!({"type":"object","properties":{
            "flag":{"type":"boolean"},"i":{"type":"integer","minimum":0},"v":{"type":"number","maximum":4},
            "label":{"type":"string","enum":["a","b"]},"word":{"type":"string","maxLength":3}
        },"required":["flag","i"]}))).unwrap();
        let valid = json!({"action":"accept","content":{"flag":false,"i":0,"v":0.5,"label":"b"}});
        assert_eq!(
            InteractionResponse::validate(&req.fields, &valid)
                .unwrap()
                .value(),
            valid
        );
        for (k, v) in [
            ("flag", json!("false")),
            ("i", json!(-1)),
            ("i", json!(1.5)),
            ("v", json!(5)),
            ("label", json!("other")),
            ("unknown", json!(true)),
            ("word", json!("long")),
        ] {
            let mut bad = valid.clone();
            bad["content"][k] = v;
            assert!(InteractionResponse::validate(&req.fields, &bad).is_err());
        }
        assert!(
            InteractionResponse::validate(
                &req.fields,
                &json!({"action":"accept","content":{"i":0}})
            )
            .is_err()
        );
    }
    #[test]
    fn unsafe_or_unsupported_forms_are_never_confirmation() {
        for schema in [
            Value::Null,
            json!({"type":"object"}),
            json!({"properties":{}}),
            json!({"type":"object","properties":{"password":{"type":"string"}}}),
            json!({"type":"object","properties":{"a":{"type":"string","pattern":"."}}}),
            json!({"type":"object","properties":{"a":{"type":"array"}}}),
            json!({"type":"object","properties":{},"required":["missing"]}),
        ] {
            assert!(mcp(&payload(schema)).is_err());
        }
        assert!(input(&json!({"questions":[{"id":"q","question":"Hello"},{"id":"r","question":"Hi","isSecret":true}]})).is_err());
    }
}
