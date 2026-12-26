//! The daemon owns the same scene contract as ui/boardRenderer/protocol.ts.
//! Only commit a patch after checking the combined snapshot, including references.
use regex::Regex;
use serde_json::{Map, Value, json};
use std::{collections::HashSet, sync::LazyLock};

const TONES: &[&str] = &["blue", "orange", "purple", "green", "red"];
const STATES: &[&str] = &["pending", "running", "done", "failed", "blocked", "skipped"];

pub(super) fn merge(old: Option<&Value>, mut patch: Value) -> Result<Value, String> {
    let p = patch.as_object_mut().ok_or("invalid_patch")?;
    if p.is_empty()
        || p.keys()
            .any(|k| !matches!(k.as_str(), "layout" | "components"))
    {
        return Err("invalid_patch".into());
    }
    let mut components = old
        .and_then(|v| v["components"].as_object())
        .cloned()
        .unwrap_or_default();
    if let Some(changes) = p.get_mut("components") {
        for (id, input) in changes.as_object_mut().ok_or("invalid_components")? {
            if !valid_id(id) {
                return Err("invalid_component_id".into());
            }
            let updated = update(components.remove(id), input)
                .ok_or_else(|| format!("invalid_component:{id}"))?;
            components.insert(id.clone(), updated);
            if components.len() > 96 {
                return Err("too_many_components".into());
            }
        }
    }
    let layout = p
        .remove("layout")
        .or_else(|| old.map(|v| v["layout"].clone()))
        .ok_or("missing_layout")?;
    if !valid_layout(&layout, &components) {
        return Err("invalid_layout".into());
    }
    let result = Value::Object(Map::from_iter([
        ("layout".into(), layout),
        ("components".into(), Value::Object(components)),
    ]));
    // JS measures lengths in UTF-16 code units, even for non-BMP characters.
    if result.to_string().encode_utf16().count() > 480_000 {
        return Err("scene_too_large".into());
    }
    Ok(result)
}

fn update(previous: Option<Value>, input: &mut Value) -> Option<Value> {
    let fields = input.as_object_mut()?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "type" | "data"))
    {
        return None;
    }
    let mut next = previous.unwrap_or_else(|| json!({"data": {}}));
    if let Some(kind) = fields.remove("type") {
        if next.get("type").is_some_and(|prev| prev != &kind) {
            return None;
        }
        next["type"] = kind;
    }
    // Shallow merge: ordered collections and HTML bodies are replaced as a whole.
    next["data"]
        .as_object_mut()?
        .append(fields.get_mut("data")?.as_object_mut()?);
    valid_data(next["type"].as_str()?, &next["data"]).then_some(next)
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        && !matches!(id, "__proto__" | "constructor" | "prototype")
}

fn valid_layout(root: &Value, components: &Map<String, Value>) -> bool {
    let mut seen = HashSet::new();
    let mut pending = vec![(root, 0)];
    let mut count = 0;
    while let Some((node, depth)) = pending.pop() {
        count += 1;
        if depth > 12 || count > 160 {
            return false;
        }
        if let Some(id) = node.as_str() {
            if !components.contains_key(id) || !seen.insert(id) {
                return false;
            }
            continue;
        }
        let Some(obj) = node.as_object() else {
            return false;
        };
        let ratio = obj.get("ratio");
        if obj.len() != 1 + usize::from(ratio.is_some()) {
            return false;
        }
        if let Some(panel) = obj.get("panel") {
            if ratio.is_some() {
                return false;
            }
            pending.push((panel, depth + 1));
            continue;
        }
        let Some(children) = obj
            .get("row")
            .or_else(|| obj.get("column"))
            .and_then(Value::as_array)
        else {
            return false;
        };
        if children.is_empty() || children.len() + pending.len() + count > 160 {
            return false;
        }
        if let Some(ratio) = ratio
            && !(obj.contains_key("row")
                && ratio.as_array().is_some_and(|r| {
                    r.len() == children.len()
                        && r.iter()
                            .all(|v| v.as_f64().is_some_and(|n| n > 0. && n <= 100.))
                }))
        {
            return false;
        }
        pending.extend(children.iter().map(|child| (child, depth + 1)));
    }
    true
}

fn label(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 2000)
}

fn optional_text(obj: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|&key| {
        obj[key].is_null()
            || obj[key]
                .as_str()
                .is_some_and(|s| s.encode_utf16().count() <= 2000)
    })
}

fn choice(obj: &Value, key: &str, allowed: &[&str]) -> bool {
    obj.get(key)
        .is_none_or(|v| v.as_str().is_some_and(|s| allowed.contains(&s)))
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.abs() <= 1e15)
}

fn proportion(value: &Value, total: &Value) -> bool {
    matches!((number(value), number(total)), (Some(v), Some(t)) if t > 0. && v >= 0. && v <= t)
}

fn list(v: &Value) -> Option<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .filter(|a| (1..=100).contains(&a.len()))
}

fn chart(d: &Value) -> bool {
    let kind = d["kind"].as_str();
    if kind == Some("ring") {
        return if d["max"].is_null() {
            number(&d["value"]).is_some_and(|n| (0.0..=100.0).contains(&n))
        } else {
            proportion(&d["value"], &d["max"])
        };
    }
    let Some(rows) = list(&d["values"]) else {
        return false;
    };
    let pie = kind == Some("pie");
    matches!(kind, Some("bar" | "line" | "pie"))
        && rows.iter().all(|row| {
            label(&row["label"])
                && number(&row["value"]).is_some_and(|n| !pie || n >= 0.)
                && (row["id"].is_null() || row["id"].as_str().is_some_and(valid_id))
                && (row["tone"].is_null() || choice(row, "tone", TONES))
        })
        && (!pie
            || rows
                .iter()
                .any(|row| number(&row["value"]).is_some_and(|n| n > 0.)))
}

fn collection(kind: &str, d: &Value) -> bool {
    let key = if kind == "graph" { "nodes" } else { "items" };
    let Some(items) = list(&d[key]) else {
        return false;
    };
    let mut ids = HashSet::new();
    for item in items {
        let Some(id) = item["id"].as_str() else {
            return false;
        };
        if !valid_id(id)
            || !ids.insert(id)
            || !label(&item["label"])
            || !optional_text(item, &["detail", "note"])
            || !choice(item, "status", STATES)
            || !choice(item, "tone", TONES)
            || !choice(item, "shape", &["rect", "folder", "database", "decision"])
            || !(item["attempt"].is_null()
                || item["attempt"]
                    .as_f64()
                    .is_some_and(|n| n > 0. && n < 9_007_199_254_740_992. && n.fract() == 0.))
        {
            return false;
        }
    }
    let known = |v: &Value| v.as_str().is_some_and(|id| ids.contains(id));
    match kind {
        "topics" => {
            choice(d, "variant", &["compact", "expanded", "auto"])
                && (d["focus"].is_null() || known(&d["focus"]))
        }
        "graph" => {
            choice(d, "direction", &["right", "down"])
                && d["edges"].as_array().is_some_and(|edges| {
                    edges.len() <= 200
                        && edges.iter().all(|e| {
                            known(&e["from"]) && known(&e["to"]) && optional_text(e, &["label"])
                        })
                })
        }
        _ => true,
    }
}

// Early rejection for active content. Passing this check never makes HTML trusted:
// the renderer still rebuilds an inert tree with the DOM and CSS allowlists.
fn artwork(body: &Value) -> bool {
    static ACTIVE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)
            <\s*/?\s*(script|style|iframe|object|link|embed|img|image|use|a|foreignobject|
                        form|input|button|audio|video|meta|base|animate\w*|set)\b
            | <[^>]*[\s/](on\w+|href|src|xlink:href)\s*=
            | \b(url|expression)\s*\( | @import\b
        ",
        )
    });
    body.as_str().is_some_and(|s| {
        !s.trim().is_empty()
            && s.encode_utf16().count() <= 64_000
            && ACTIVE.as_ref().is_ok_and(|re| !re.is_match(s))
    })
}

fn valid_data(kind: &str, d: &Value) -> bool {
    if !optional_text(
        d,
        &[
            "title", "text", "eyebrow", "subtitle", "unit", "prefix", "detail", "alt",
        ],
    ) {
        return false;
    }
    match kind {
        "text" => {
            (label(&d["title"]) || label(&d["text"]))
                && choice(d, "variant", &["body", "caption", "hero", "heading"])
        }
        "metric" => {
            label(&d["label"])
                && d.get("value")
                    .is_some_and(|v| v.is_null() || number(v).is_some())
                && (d["previous"].is_null() || number(&d["previous"]).is_some())
                && choice(d, "better", &["higher", "lower"])
        }
        "progress" => {
            label(&d["label"]) && (d["value"].is_null() || proportion(&d["value"], &d["total"]))
        }
        "callout" => {
            label(&d["text"])
                && choice(
                    d,
                    "kind",
                    &["info", "warning", "success", "error", "action"],
                )
        }
        "suggestions" => list(&d["items"]).is_some_and(|items| {
            items.iter().all(|i| {
                label(&i["title"]) && label(&i["prompt"]) && optional_text(i, &["description"])
            })
        }),
        "chart" => chart(d),
        "graph" | "topics" | "checklist" => collection(kind, d),
        "html" => artwork(&d["body"]),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
