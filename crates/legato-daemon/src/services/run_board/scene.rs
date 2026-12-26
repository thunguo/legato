//! The daemon owns the same scene contract as ui/boardRenderer/protocol.ts.
//! Only commit a patch after checking the combined snapshot, including references.
use regex::Regex;
use serde_json::{Map, Value, json};
use std::{collections::HashSet, sync::LazyLock};

const TONES: &[&str] = &["blue", "orange", "purple", "green", "red"];
const STATES: &[&str] = &["pending", "running", "done", "failed", "blocked", "skipped"];

pub(super) fn merge(old: Option<&Value>, mut patch: Value) -> Result<Value, String> {
    let p = patch.as_object_mut().ok_or("patch: send a JSON object")?;
    if p.is_empty()
        || p.keys()
            .any(|k| !matches!(k.as_str(), "layout" | "components"))
    {
        return Err("patch: provide layout, components or both without extra fields".into());
    }
    let mut components = old
        .and_then(|v| v["components"].as_object())
        .cloned()
        .unwrap_or_default();
    if let Some(changes) = p.get_mut("components") {
        for (id, input) in changes
            .as_object_mut()
            .ok_or("components: use an object keyed by component ID")?
        {
            if !valid_id(id) {
                return Err(
                    "components: use non-reserved IDs of 1–64 ASCII letters, digits, _ or -".into(),
                );
            }
            let updated = update(components.remove(id), input)
                .map_err(|error| format!("components.{id}{error}"))?;
            components.insert(id.clone(), updated);
            if components.len() > 96 {
                return Err("components: the merged scene can have at most 96 components".into());
            }
        }
    }
    let layout = p
        .remove("layout")
        .or_else(|| old.map(|v| v["layout"].clone()))
        .ok_or("layout: include a layout with the first picture")?;
    validate_layout(&layout, &components)?;
    let result = Value::Object(Map::from_iter([
        ("layout".into(), layout),
        ("components".into(), Value::Object(components)),
    ]));
    // JS measures lengths in UTF-16 code units, even for non-BMP characters.
    if result.to_string().encode_utf16().count() > 480_000 {
        return Err("patch: reduce the merged scene to 480000 UTF-16 code units or less".into());
    }
    Ok(result)
}

// Only a validated component ID can enter model feedback. Error suffixes are fixed.
fn update(previous: Option<Value>, input: &mut Value) -> Result<Value, &'static str> {
    let fields = input.as_object_mut().ok_or(": use a component object")?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "type" | "data"))
    {
        return Err(": use only type and data");
    }
    let mut next = previous.unwrap_or_else(|| json!({"data": {}}));
    if let Some(kind) = fields.remove("type") {
        if next.get("type").is_some_and(|prev| prev != &kind) {
            return Err(".type: changing component type requires a new ID");
        }
        next["type"] = kind;
    }
    // Shallow merge: ordered collections and HTML bodies are replaced as a whole.
    let data = fields
        .get_mut("data")
        .and_then(Value::as_object_mut)
        .ok_or(".data: supply a data object")?;
    next["data"]
        .as_object_mut()
        .ok_or(".data: expected a data object")?
        .append(data);
    let kind = next["type"]
        .as_str()
        .ok_or(".type: new components need type and complete data")?;
    validate_data(kind, &next["data"])?;
    Ok(next)
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        && !matches!(id, "__proto__" | "constructor" | "prototype")
}

fn validate_layout(root: &Value, components: &Map<String, Value>) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut pending = vec![(root, 0)];
    let mut count = 0;
    while let Some((node, depth)) = pending.pop() {
        count += 1;
        if depth > 12 || count > 160 {
            return Err("layout: limit depth to 12 and node count to 160".into());
        }
        if let Some(id) = node.as_str() {
            if !valid_id(id) {
                return Err("layout: reference a valid component ID".into());
            }
            if !components.contains_key(id) {
                return Err(format!(
                    "layout: define missing component {id} with type and data"
                ));
            }
            if !seen.insert(id) {
                return Err(format!("layout: reference component {id} only once"));
            }
            continue;
        }
        let Some(obj) = node.as_object() else {
            return Err("layout: use a component ID or a row, column or panel object".into());
        };
        let ratio = obj.get("ratio");
        if obj.len() != 1 + usize::from(ratio.is_some()) {
            return Err("layout: each container needs exactly one of row, column or panel".into());
        }
        if let Some(panel) = obj.get("panel") {
            if ratio.is_some() {
                return Err("layout: ratio is only allowed on a row".into());
            }
            pending.push((panel, depth + 1));
            continue;
        }
        let Some(children) = obj
            .get("row")
            .or_else(|| obj.get("column"))
            .and_then(Value::as_array)
        else {
            return Err("layout: row and column require an array of children".into());
        };
        if children.is_empty() || children.len() + pending.len() + count > 160 {
            return Err(
                "layout: containers need children and the tree must fit in 160 nodes".into(),
            );
        }
        if let Some(ratio) = ratio
            && !(obj.contains_key("row")
                && ratio.as_array().is_some_and(|r| {
                    r.len() == children.len()
                        && r.iter()
                            .all(|v| v.as_f64().is_some_and(|n| n > 0. && n <= 100.))
                }))
        {
            return Err("layout: ratio needs one number in (0, 100] for each row child".into());
        }
        pending.extend(children.iter().map(|child| (child, depth + 1)));
    }
    Ok(())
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

fn chart(d: &Value) -> Result<(), &'static str> {
    let kind = d["kind"].as_str();
    if kind == Some("ring") {
        let max = if d["max"].is_null() {
            100.0
        } else {
            number(&d["max"])
                .filter(|&n| n > 0.0)
                .ok_or(".data.max: ring maximum must be positive and at most 1e15")?
        };
        return number(&d["value"])
            .is_some_and(|n| (0.0..=max).contains(&n))
            .then_some(())
            .ok_or(".data.value: ring value must be between zero and max (default 100)");
    }
    if !matches!(kind, Some("bar" | "line" | "pie")) {
        return Err(".data.kind: use bar, line, pie or ring");
    }
    let rows = list(&d["values"]).ok_or(".data.values: supply 1–100 labeled numeric values")?;
    let pie = kind == Some("pie");
    (rows.iter().all(|row| {
            label(&row["label"])
                && number(&row["value"]).is_some_and(|n| !pie || n >= 0.)
                && (row["id"].is_null() || row["id"].as_str().is_some_and(valid_id))
                && (row["tone"].is_null() || choice(row, "tone", TONES))
        })
        && (!pie
            || rows
                .iter()
                .any(|row| number(&row["value"]).is_some_and(|n| n > 0.))))
        .then_some(()).ok_or(".data.values: supply labeled numeric values with valid IDs and tones. Pie needs nonnegative values and a positive sum")
}

fn collection(kind: &str, d: &Value) -> Result<(), &'static str> {
    let (key, error) = if kind == "graph" {
        (
            "nodes",
            ".data.nodes: supply 1–100 labeled nodes with unique IDs and valid node attributes",
        )
    } else {
        (
            "items",
            ".data.items: supply 1–100 labeled items with unique IDs. Use pending, running, done, failed, blocked or skipped for status",
        )
    };
    let items = list(&d[key]).ok_or(error)?;
    let mut ids = HashSet::new();
    for item in items {
        let id = item["id"].as_str().ok_or(error)?;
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
            return Err(error);
        }
    }
    let known = |v: &Value| v.as_str().is_some_and(|id| ids.contains(id));
    match kind {
        "topics" if !choice(d, "variant", &["compact", "expanded", "auto"]) => {
            Err(".data.variant: use compact, expanded or auto")
        }
        "topics" if !d["focus"].is_null() && !known(&d["focus"]) => Err(".data.focus: reference an item ID or use null"),
        "graph" if !choice(d, "direction", &["right", "down"]) => Err(".data.direction: use right or down"),
        "graph" => d["edges"].as_array().is_some_and(|edges| {
                    edges.len() <= 200
                        && edges.iter().all(|e| {
                            known(&e["from"]) && known(&e["to"]) && optional_text(e, &["label"])
                        })
                }).then_some(()).ok_or(".data.edges: supply up to 200 edges with known from/to node IDs and optional text labels"),
        _ => Ok(()),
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

fn validate_data(kind: &str, d: &Value) -> Result<(), &'static str> {
    if !optional_text(
        d,
        &[
            "title", "text", "eyebrow", "subtitle", "unit", "prefix", "detail", "alt",
        ],
    ) {
        return Err(
            ".data: optional text fields must be strings of at most 2000 UTF-16 code units or null",
        );
    }
    let (valid, error) = match kind {
        "text" => (
            (label(&d["title"]) || label(&d["text"]))
                && choice(d, "variant", &["body", "caption", "hero", "heading"]),
            ".data: provide title or text and use variant body, caption, hero or heading",
        ),
        "metric" => {
            if !label(&d["label"]) {
                return Err(".data.label: provide a nonempty label up to 2000 UTF-16 code units");
            }
            if !d
                .get("value")
                .is_some_and(|v| v.is_null() || number(v).is_some())
            {
                return Err(
                    ".data.value: use a number within ±1e15 or null and put the unit in data.unit",
                );
            }
            if !d["previous"].is_null() && number(&d["previous"]).is_none() {
                return Err(".data.previous: use a number within ±1e15 or null");
            }
            (
                choice(d, "better", &["higher", "lower"]),
                ".data.better: use higher or lower",
            )
        }
        "progress" => (
            label(&d["label"]) && (d["value"].is_null() || proportion(&d["value"], &d["total"])),
            ".data: provide a label and use null or a value between 0 and a positive total",
        ),
        "callout" => (
            label(&d["text"])
                && choice(
                    d,
                    "kind",
                    &["info", "warning", "success", "error", "action"],
                ),
            ".data: provide text and use kind info, warning, success, error or action",
        ),
        "suggestions" => (
            list(&d["items"]).is_some_and(|items| {
                items.iter().all(|i| {
                    label(&i["title"]) && label(&i["prompt"]) && optional_text(i, &["description"])
                })
            }),
            ".data.items: supply 1–100 suggestions with title, prompt and optional description",
        ),
        "chart" => return chart(d),
        "graph" | "topics" | "checklist" => return collection(kind, d),
        "html" => (
            artwork(&d["body"]),
            ".data.body: supply inert inline HTML or SVG up to 64000 UTF-16 code units without scripts, event handlers or external resources",
        ),
        _ => {
            return Err(
                ".type: use text, metric, progress, callout, suggestions, chart, graph, topics, checklist or html",
            );
        }
    };
    valid.then_some(()).ok_or(error)
}

#[cfg(test)]
mod tests;
