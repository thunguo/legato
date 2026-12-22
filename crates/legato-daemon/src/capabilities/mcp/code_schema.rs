//! Restricted JSON Schema for code calls. The approved input must declare an object
//! (the cache also uses `{}` for missing schemas). Check the whole schema before
//! matching, including unused definitions and absent optional properties. Never
//! use a discovery signature for authorization or argument validation.
//!
//! Supports type unions, object/array/string size bounds, numeric bounds,
//! scalar const/enum, allOf/anyOf/oneOf and direct local definitions. No
//! patterns, formats, tuple schemas, external resources or extension keywords.
//! Numeric assertions use the cache's serde_json representation. Require
//! round-tripping decimal literals and magnitudes below 2^53 for comparisons.

use std::collections::BTreeSet;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::de::{self, Deserialize, Deserializer, Visitor};
use serde_json::{Map, Value, json};

const INPUT_BYTES: usize = 64 * 1024;
const MAX_DEPTH: usize = 32;
const LIMIT: &str = "code tool validation limit exceeded";
const INVALID: &str = "invalid or unsupported code tool input schema";
const MISMATCH: &str = "code tool arguments do not match the input schema";
const TYPES: &[&str] = &[
    "null", "boolean", "integer", "number", "string", "array", "object",
];
const RANGES: &[&str] = &[
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
    "minProperties",
    "maxProperties",
];

type Check<T> = Result<T, &'static str>;

// Reject duplicate members before Value's last-write-wins behavior can discard
// an assertion. Keep serde_json's own recursion guard enabled during parsing.
struct SchemaJson(Value);

impl<'de> Deserialize<'de> for SchemaJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Parse;
        impl<'de> Visitor<'de> for Parse {
            type Value = SchemaJson;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON with unique keys")
            }
            fn visit_unit<E>(self) -> Result<SchemaJson, E> {
                Ok(SchemaJson(Value::Null))
            }
            fn visit_bool<E>(self, v: bool) -> Result<SchemaJson, E> {
                Ok(SchemaJson(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<SchemaJson, E> {
                Ok(SchemaJson(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<SchemaJson, E> {
                Ok(SchemaJson(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<SchemaJson, E> {
                Ok(SchemaJson(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> Result<SchemaJson, E> {
                Ok(SchemaJson(v.into()))
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<SchemaJson, A::Error> {
                let mut array = Vec::new();
                while let Some(SchemaJson(item)) = seq.next_element()? {
                    array.push(item);
                }
                Ok(SchemaJson(Value::Array(array)))
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<SchemaJson, A::Error> {
                let mut object = Map::new();
                while let Some(name) = map.next_key::<String>()? {
                    let SchemaJson(value) = map.next_value()?;
                    if object.insert(name, value).is_some() {
                        return Err(de::Error::custom(INVALID));
                    }
                }
                Ok(SchemaJson(Value::Object(object)))
            }
        }
        deserializer.deserialize_any(Parse)
    }
}

// Check the tree even where the schema allows arbitrary values. Bound keys and
// strings before serialization or scanning. Transport limits still apply on ingress.
struct TreeBudget {
    nodes: usize,
    bytes: usize,
}

impl TreeBudget {
    fn visit(&mut self, value: &Value, depth: usize) -> Check<()> {
        if depth > MAX_DEPTH || self.nodes == 0 {
            return Err(LIMIT);
        }
        self.nodes -= 1;
        match value {
            Value::Object(map) => {
                for (name, item) in map {
                    self.bytes = self.bytes.checked_sub(name.len()).ok_or(LIMIT)?;
                    self.visit(item, depth + 1)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.visit(item, depth + 1)?;
                }
            }
            Value::String(text) => self.bytes = self.bytes.checked_sub(text.len()).ok_or(LIMIT)?,
            _ => {}
        }
        Ok(())
    }
}

fn bounded_input(value: &Value) -> Check<()> {
    TreeBudget {
        nodes: 8192,
        bytes: INPUT_BYTES,
    }
    .visit(value, 0)?;
    if serde_json::to_vec(value).map_err(|_| LIMIT)?.len() > INPUT_BYTES {
        return Err(LIMIT);
    }
    Ok(())
}

struct Validator<'a> {
    root: &'a Value,
    remaining: usize,
    started: Instant,
}

impl<'a> Validator<'a> {
    fn new(root: &'a Value, started: Instant) -> Check<Self> {
        let mut validator = Self {
            root,
            remaining: 16384,
            started,
        };
        bounded_input(root)?;
        if root.get("type").and_then(Value::as_str) != Some("object") {
            return Err(INVALID);
        }
        validator.check_schema(root, 0)?;
        Ok(validator)
    }

    fn charge(&mut self, work: usize, depth: usize) -> Check<()> {
        self.remaining = self.remaining.checked_sub(work).ok_or(LIMIT)?;
        if depth > MAX_DEPTH || self.started.elapsed() > Duration::from_millis(50) {
            return Err(LIMIT);
        }
        Ok(())
    }

    // Only direct references to root definitions with plain, unescaped names.
    // No URI resolution, anchors, reference siblings or recursive definitions.
    fn resolve(&self, reference: &Value) -> Check<&'a Value> {
        let (defs, name) = reference
            .as_str()
            .and_then(|s| s.strip_prefix("#/"))
            .and_then(|s| s.split_once('/'))
            .ok_or(INVALID)?;
        if !matches!(defs, "$defs" | "definitions")
            || name.is_empty()
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return Err(INVALID);
        }
        self.root
            .get(defs)
            .and_then(|map| map.get(name))
            .ok_or(INVALID)
    }

    fn check_schema(&mut self, schema: &Value, depth: usize) -> Check<()> {
        self.charge(1, depth)?;
        if schema.is_boolean() {
            return Ok(());
        }
        let object = schema.as_object().ok_or(INVALID)?;
        if object.contains_key("$ref") && object.len() != 1 {
            return Err(INVALID);
        }
        for (key, v) in object {
            match key.as_str() {
                "$schema"
                    if depth == 0
                        && matches!(
                            v.as_str(),
                            Some(
                                "https://json-schema.org/draft/2020-12/schema"
                                    | "https://json-schema.org/draft/2019-09/schema"
                                    | "http://json-schema.org/draft-07/schema#"
                            )
                        ) => {}
                "title" | "description" | "$comment" if v.is_string() => {}
                "default" => {}
                "examples" if v.is_array() => {}
                "deprecated" | "readOnly" | "writeOnly" if v.is_boolean() => {}
                "$ref" => self.check_schema(self.resolve(v)?, depth + 1)?,
                "$defs" | "definitions" if depth != 0 => return Err(INVALID),
                "properties" | "$defs" | "definitions" => {
                    for child in v.as_object().ok_or(INVALID)?.values() {
                        self.check_schema(child, depth + 1)?;
                    }
                }
                "additionalProperties" | "items" => self.check_schema(v, depth + 1)?,
                "allOf" | "anyOf" | "oneOf" => {
                    for child in nonempty_list(v)? {
                        self.check_schema(child, depth + 1)?;
                    }
                }
                "required" => {
                    self.charge(v.as_array().ok_or(INVALID)?.len(), depth)?;
                    check_names(v, false)?;
                }
                "type" if v.as_str().is_some_and(|name| TYPES.contains(&name)) => {}
                "type" => check_names(v, true)?,
                "const" if scalar(v) => {}
                "enum" => {
                    let variants = nonempty_list(v)?;
                    self.charge(variants.len() * variants.len(), depth)?;
                    for (i, item) in variants.iter().enumerate() {
                        if !scalar(item) || variants[..i].iter().any(|x| equal(x, item)) {
                            return Err(INVALID);
                        }
                    }
                }
                "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum"
                    if number(v).is_some() => {}
                "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties"
                | "maxProperties"
                    if v.is_u64() => {}
                _ => return Err(INVALID),
            }
        }
        Ok(())
    }
}

fn nonempty_list(v: &Value) -> Check<&[Value]> {
    v.as_array()
        .filter(|list| !list.is_empty())
        .map(Vec::as_slice)
        .ok_or(INVALID)
}

fn check_names(v: &Value, types: bool) -> Check<()> {
    let values = if types {
        nonempty_list(v)?
    } else {
        v.as_array().ok_or(INVALID)?
    };
    let mut seen = BTreeSet::new();
    for item in values {
        let name = item.as_str().ok_or(INVALID)?;
        if (types && !TYPES.contains(&name)) || !seen.insert(name) {
            return Err(INVALID);
        }
    }
    Ok(())
}

// Compare serde_json numbers within the exact integer range of binary64.
// Larger magnitudes are rejected for comparisons to avoid rounded aliases.
fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.abs() < 9_007_199_254_740_992.0)
}

fn scalar(value: &Value) -> bool {
    value.is_null() || value.is_boolean() || value.is_string() || number(value).is_some()
}

fn equal(left: &Value, right: &Value) -> bool {
    if left.is_number() {
        number(left).is_some_and(|n| Some(n) == number(right))
    } else {
        left == right
    }
}

fn has_type(kind: &Value, value: &Value) -> bool {
    match kind.as_str() {
        Some("object") => value.is_object(),
        Some("array") => value.is_array(),
        Some("string") => value.is_string(),
        Some("null") => value.is_null(),
        Some("boolean") => value.is_boolean(),
        Some("number") => value.is_number(),
        Some("integer") => value.as_f64().is_some_and(|n| n.fract() == 0.0),
        _ => false,
    }
}

fn in_range(schema: &Value, size: usize, min: &str, max: &str) -> bool {
    let size = size as u64;
    schema
        .get(min)
        .and_then(Value::as_u64)
        .is_none_or(|n| n <= size)
        && schema
            .get(max)
            .and_then(Value::as_u64)
            .is_none_or(|n| n >= size)
}

impl Validator<'_> {
    // A limit error must propagate through unions, never count as a failed branch.
    fn accepts(&mut self, schema: &Value, value: &Value, depth: usize) -> Check<bool> {
        self.charge(1, depth)?;
        if let Some(allowed) = schema.as_bool() {
            return Ok(allowed);
        }
        if let Some(reference) = schema.get("$ref") {
            return self.accepts(self.resolve(reference)?, value, depth + 1);
        }
        if let Some(kind) = schema.get("type")
            && !has_type(kind, value)
            && !kind
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| has_type(k, value)))
        {
            return Ok(false);
        }
        if schema.get("const").is_some_and(|item| !equal(item, value)) {
            return Ok(false);
        }
        if let Some(variants) = schema.get("enum").and_then(Value::as_array) {
            self.charge(variants.len(), depth)?;
            if !variants.iter().any(|item| equal(item, value)) {
                return Ok(false);
            }
        }
        for op in ["allOf", "anyOf", "oneOf"] {
            if let Some(branches) = schema.get(op).and_then(Value::as_array) {
                let mut matches = 0;
                for branch in branches {
                    if self.accepts(branch, value, depth + 1)? {
                        matches += 1;
                    }
                }
                if matches == 0
                    || (op == "allOf" && matches != branches.len())
                    || (op == "oneOf" && matches != 1)
                {
                    return Ok(false);
                }
            }
        }
        match value {
            Value::Object(map) => {
                if !in_range(schema, map.len(), "minProperties", "maxProperties") {
                    return Ok(false);
                }
                if let Some(names) = schema.get("required").and_then(Value::as_array) {
                    self.charge(names.len(), depth)?;
                    for name in names {
                        if !map.contains_key(name.as_str().ok_or(INVALID)?) {
                            return Ok(false);
                        }
                    }
                }
                self.charge(map.len(), depth)?;
                for (name, item) in map {
                    let child = schema
                        .get("properties")
                        .and_then(|props| props.get(name))
                        .or_else(|| schema.get("additionalProperties"));
                    if let Some(child) = child
                        && !self.accepts(child, item, depth + 1)?
                    {
                        return Ok(false);
                    }
                }
            }
            Value::Array(items) => {
                if !in_range(schema, items.len(), "minItems", "maxItems") {
                    return Ok(false);
                }
                if let Some(child) = schema.get("items") {
                    for item in items {
                        if !self.accepts(child, item, depth + 1)? {
                            return Ok(false);
                        }
                    }
                }
            }
            Value::String(text) => {
                return Ok(in_range(
                    schema,
                    text.chars().count(),
                    "minLength",
                    "maxLength",
                ));
            }
            Value::Number(_) => {
                let n = number(value).ok_or(LIMIT)?;
                for key in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
                    if let Some(bound) = schema.get(key).and_then(number) {
                        let satisfied = match key {
                            "minimum" => n >= bound,
                            "maximum" => n <= bound,
                            "exclusiveMinimum" => n > bound,
                            _ => n < bound,
                        };
                        if !satisfied {
                            return Ok(false);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(true)
    }
}

// The cache writes compact serde_json numbers. Check the original tokens after
// syntax validation because a rounded bound (e.g. 1.00000000000000001) or an
// underflowed constant could otherwise widen the accepted argument set.
fn check_number_tokens(json: &str) -> Check<()> {
    let mut bytes = json.bytes().enumerate().peekable();
    while let Some((start, byte)) = bytes.next() {
        match byte {
            b'"' => {
                while let Some((_, literal)) = bytes.next() {
                    match literal {
                        b'"' => break,
                        b'\\' => {
                            bytes.next();
                        }
                        _ => {}
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                while bytes
                    .next_if(|(_, b)| matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'))
                    .is_some()
                {}
                let end = bytes.peek().map_or(json.len(), |(i, _)| *i);
                let raw = &json[start..end];
                let number = raw.parse::<serde_json::Number>().map_err(|_| INVALID)?;
                if number.to_string() != raw {
                    return Err(INVALID);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Validate the approved schema independently of discovery. All diagnostics are
/// fixed strings, including malformed JSON and invalid property names.
pub(super) fn validate(schema_json: &str, args: &Value) -> Result<(), String> {
    if schema_json.len() > INPUT_BYTES {
        return Err(LIMIT.into());
    }
    if !args.is_object() {
        return Err(MISMATCH.into());
    }
    let started = Instant::now();
    let SchemaJson(schema) = serde_json::from_str(schema_json).map_err(|_| INVALID)?;
    check_number_tokens(schema_json)?;
    let mut validator = Validator::new(&schema, started)?;
    bounded_input(args)?;
    let accepted = validator.accepts(&schema, args, 0)?;
    validator.charge(0, 0)?;
    if !accepted {
        return Err(MISMATCH.into());
    }
    Ok(())
}

const SIGNATURE_BYTES: usize = 1024;
const SIGNATURE_FIELDS: usize = 8;

fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn displayable(s: &str) -> bool {
    s.len() <= 64 && !s.contains(hidden)
}

impl<'a> Validator<'a> {
    fn hint(
        &self,
        mut schema: &'a Value,
        include_items: bool,
        truncated: &mut bool,
    ) -> Check<Value> {
        // The preflight above has already bounded all reference chains.
        while let Some(reference) = schema.get("$ref") {
            schema = self.resolve(reference)?;
        }
        let mut hint = json!({"type": "unknown"});
        if let Some(kind) = schema.get("type") {
            hint["type"] = kind.clone();
        }
        if let Some(allowed) = schema.as_bool() {
            hint["allowed"] = Value::Bool(allowed);
        }
        for &key in RANGES {
            if let Some(bound) = schema.get(key) {
                hint[key] = bound.clone();
            }
        }
        if let Some(variants) = schema.get("enum").and_then(Value::as_array) {
            let shown: Vec<_> = variants
                .iter()
                .take(4)
                .filter(|v| v.as_str().is_none_or(displayable))
                .cloned()
                .collect();
            *truncated |= shown.len() != variants.len();
            if !shown.is_empty() {
                hint["enum"] = Value::Array(shown);
            }
        }
        if let Some(item) = schema.get("const") {
            if item.as_str().is_none_or(displayable) {
                hint["const"] = item.clone();
            } else {
                *truncated = true;
            }
        }
        for op in ["allOf", "anyOf", "oneOf"] {
            if let Some(branches) = schema.get(op).and_then(Value::as_array) {
                hint[op] = branches.len().into();
                *truncated = true;
            }
        }
        if let Some(child) = schema.get("items") {
            if include_items {
                hint["items"] = self.hint(child, false, truncated)?;
            } else {
                *truncated = true;
            }
        }
        *truncated |= schema.get("properties").is_some()
            || schema.get("additionalProperties").is_some()
            || schema.get("required").is_some();
        Ok(hint)
    }
}

/// JSON data only. Names are values, never executable identifiers or object
/// keys. The serializer handles quoting. Omit prose, defaults and examples.
pub(super) fn signature(schema: &Value) -> Value {
    let Ok(validator) = Validator::new(schema, Instant::now()) else {
        return json!({"fields": [], "output": "unknown", "unsupported": true});
    };
    let mut result = json!({"fields": [], "output": "unknown", "truncated": false});
    let mut truncated = [
        "allOf",
        "anyOf",
        "oneOf",
        "const",
        "enum",
        "minProperties",
        "maxProperties",
    ]
    .iter()
    .any(|key| schema.get(key).is_some());
    if let Some(extra) = schema.get("additionalProperties") {
        if extra.is_boolean() {
            result["additionalProperties"] = extra.clone();
        } else {
            truncated = true;
        }
    }
    let required: BTreeSet<_> = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut fields = Vec::new();
    let mut shown_required = 0;
    let mut size = result.to_string().len();
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        let ordered = props
            .iter()
            .filter(|(k, _)| required.contains(k.as_str()))
            .chain(props.iter().filter(|(k, _)| !required.contains(k.as_str())));
        for (name, prop) in ordered
            .filter(|(k, _)| displayable(k))
            .take(SIGNATURE_FIELDS)
        {
            let Ok(mut field) = validator.hint(prop, true, &mut truncated) else {
                continue;
            };
            let mandatory = required.contains(name.as_str());
            field["name"] = Value::String(name.clone());
            field["required"] = Value::Bool(mandatory);
            let extra = field.to_string().len() + usize::from(!fields.is_empty());
            if size + extra > SIGNATURE_BYTES {
                break;
            }
            size += extra;
            shown_required += usize::from(mandatory);
            fields.push(field);
        }
        truncated |= fields.len() != props.len();
    }
    result["fields"] = Value::Array(fields);
    result["truncated"] = Value::Bool(truncated || shown_required != required.len());
    result
}

// Fixed patterns only. Inspect embedded credentials in text, including MCP
// results carrying serialized JSON, even when the surrounding key is innocuous.
static SENSITIVE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r#"(?ix)
    password | passwd | passphrase | secret | token | credential | cookie | authorization | bearer | auth[_.-]?header
    | (?:credit[_.-]?card|card[_.-]?number|social[_.-]?security|recovery[_.-]?code)
    | (?:api|private|access|signing|encryption|client|account)[\s_.-]*key
    | (?:^|[^a-z0-9])(?:auth|pwd|key|session(?:[_.-]?id)?|signature|sig|otp|pin|ssn|cvv)[\s"']*[:=]
    | \bbasic\s+[a-z0-9+/]{4,} | ://[^/\s@]+@ | -----begin[\s\w-]*private\s+key
    | (?:^|[^a-z0-9])(?:sk[-_]|rk_live_|gh[pousr]_|github_pat_|glpat-|xox[baprs]-|ya29\.)
    | (?:akia|asia|aiza)[a-z0-9_-]{12,} | eyj[a-z0-9_-]+\.[a-z0-9_-]+\.[a-z0-9_-]+
    | [a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}
"#,
    )
});

fn clean_text(text: &str) -> bool {
    !text.contains(|c| hidden(c) && !matches!(c, '\n' | '\r' | '\t'))
        && SENSITIVE
            .as_ref()
            .is_ok_and(|pattern| !pattern.is_match(text))
}

fn clean_value(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().all(|(name, child)| {
            let normalized: String = name
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|ch| ch.to_ascii_lowercase())
                .collect();
            !matches!(
                normalized.as_str(),
                "auth"
                    | "pwd"
                    | "pass"
                    | "key"
                    | "session"
                    | "sessionid"
                    | "signature"
                    | "sig"
                    | "otp"
                    | "pin"
                    | "ssn"
                    | "cvv"
                    | "creditcard"
                    | "cardnumber"
                    | "email"
            ) && !normalized.ends_with("key")
                && clean_text(name)
                && (normalized == *name || clean_text(&normalized))
                && clean_value(child)
        }),
        Value::Array(items) => items.iter().all(clean_value),
        Value::String(text) => clean_text(text),
        _ => true,
    }
}

/// Conservative storage veto, independent of source authorization and quotas.
/// Heuristics may flag benign data and cannot certify arbitrary, encoded or
/// split strings as public. Reject an over-budget tree without partial scanning.
pub(super) fn allows_storage(value: &Value) -> bool {
    TreeBudget {
        nodes: 131_072,
        bytes: 4 * 1024 * 1024,
    }
    .visit(value, 0)
    .is_ok()
        && clean_value(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(schema: &Value, value: &Value) -> bool {
        validate(&schema.to_string(), value).is_ok()
    }

    #[test]
    fn checks_objects_arrays_and_scalar_constraints() {
        let schema = json!({
            "type":"object", "required":["rows"], "additionalProperties":false,
            "properties":{
                "rows":{"type":"array", "minItems":1, "maxItems":2, "items":{
                    "type":"object", "required":["id"], "maxProperties":2,
                    "properties":{
                        "id":{"type":"integer", "minimum":1, "exclusiveMaximum":4},
                        "label":{"type":["null","string"], "minLength":1, "maxLength":2}
                    }, "additionalProperties":{"type":"boolean"}
                }},
                "mode":{"enum":["brief","full"]}, "v":{"const":1}
            }
        });
        assert!(valid(
            &schema,
            &json!({"rows":[{"id":1,"label":"猫🍎"},{"id":3,"label":null}], "mode":"full", "v":1.0})
        ));
        assert!(valid(&schema, &json!({"rows":[{"id":2,"flag":true}]})));
        for bad in [
            json!(null),
            json!({}),
            json!({"rows":[]}),
            json!({"rows":[{}]}),
            json!({"rows":[{"id":0}]}),
            json!({"rows":[{"id":4}]}),
            json!({"rows":[{"id":1.5}]}),
            json!({"rows":[{"id":1,"label":"abc"}]}),
            json!({"rows":[{"id":1,"flag":1}]}),
            json!({"rows":[{"id":1}], "mode":"other"}),
            json!({"rows":[{"id":1}], "v":2}),
            json!({"rows":[{"id":1}], "extra":true}),
        ] {
            assert!(!valid(&schema, &bad));
        }
    }

    #[test]
    fn checks_references_and_union_cardinality() {
        let schema = json!({"type":"object", "$defs":{"n":{"type":"number","minimum":0}},
            "properties":{"n":{"oneOf":[{"$ref":"#/$defs/n"},{"const":2}]},
                "flag":{"anyOf":[{"type":"boolean"},{"type":"null"}]}},
            "allOf":[{"required":["n"]},{"minProperties":1}]});
        assert!(valid(&schema, &json!({"n":0.25,"flag":null})));
        for bad in [
            json!({}),
            json!({"n":2.0}),
            json!({"n":-1}),
            json!({"n":0,"flag":"true"}),
        ] {
            assert!(!valid(&schema, &bad));
        }
    }

    #[test]
    fn rejects_unknown_or_malformed_assertions_even_in_unselected_schemas() {
        for child in [
            json!({"pattern":".*"}),
            json!({"format":"email"}),
            json!({"multipleOf":1}),
            json!({"minimum":"2"}),
            json!({"minItems":-1}),
            json!({"type":["string","string"]}),
            json!({"required":[1]}),
            json!({"enum":[1,1.0]}),
            json!({"anyOf":[]}),
            json!({"items":[]}),
            json!({"oneOf":[true,{"unknown":true}]}),
            json!({"additionalProperties":null}),
            json!({"$ref":"https://example.invalid/schema"}),
            json!({"$ref":"file:///schema"}),
            json!({"$ref":"#/$defs/absent"}),
            json!({"$ref":"#/$defs/x","description":"ignored"}),
        ] {
            let schema = json!({"type":"object","$defs":{"x":true},"properties":{"unused":child}});
            assert!(!valid(&schema, &json!({})));
            assert_eq!(signature(&schema)["unsupported"], true);
        }
        let cycle = json!({"type":"object", "definitions":{"x":{"$ref":"#/definitions/x"}}});
        assert!(!valid(&cycle, &json!({})));
        assert_eq!(signature(&cycle)["unsupported"], true);
    }

    #[test]
    fn rejects_ambiguous_input_and_returns_only_fixed_diagnostics() {
        let args = json!({"private-name":"private-value"});
        for schema in [
            "",
            "{}",
            "true",
            "{private-name}",
            r#"{"type":"array"}"#,
            r#"{"type":"object","additionalProperties":false,"additional\u0050roperties":true}"#,
            r#"{"type":"object","required":["private-schema"]}"#,
        ] {
            assert!(matches!(validate(schema, &args), Err(e) if e == INVALID || e == MISMATCH));
        }
    }

    #[test]
    fn rejects_precision_loss_in_numeric_assertions_only_outside_strings() {
        let args = json!({"n":1});
        for bound in ["1.00000000000000001", "1e-999", "9007199254740993"] {
            let schema =
                format!(r#"{{"type":"object","properties":{{"n":{{"minimum":{bound}}}}}}}"#);
            assert!(validate(&schema, &args).is_err());
        }
        let schema = json!({"type":"object", "description":"quoted \"1e-999\"", "properties":{
            "n":{"type":"number","minimum":-0.75,"maximum":1.0}
        }});
        assert!(valid(&schema, &args));
        assert!(!valid(&schema, &json!({"n":9007199254740993_u64})));
    }

    #[test]
    fn rejects_deep_broad_oversize_and_expanding_inputs() {
        let mut deep = Value::Null;
        for _ in 0..=MAX_DEPTH {
            deep = Value::Array(vec![deep]);
        }
        assert!(!allows_storage(&deep));
        let schema = json!({"type":"object"});
        assert!(!valid(&schema, &json!({"x":deep})));
        assert!(!valid(&schema, &json!({"x":vec![0; 9000]})));
        assert!(!valid(&schema, &json!({"x":"\n".repeat(INPUT_BYTES/2)})));
        assert!(!valid(
            &json!({"type":"object","description":"a".repeat(INPUT_BYTES)}),
            &json!({})
        ));
        let many = json!({"type":"object","properties":{"x":{"items":{"anyOf":vec![true;32]}}}});
        assert_eq!(
            validate(&many.to_string(), &json!({"x":vec![0;1024]})),
            Err(LIMIT.into())
        );
    }

    #[test]
    fn signature_is_bounded_data_with_explicit_omissions() {
        let schema = json!({"type":"object", "required":["q"], "description":"omit me",
        "properties":{
            "q":{"type":"string","enum":["hello\"()","bad\nline"],"default":"omit me"},
            "x\"()":{"type":"array","items":{"type":"integer","minimum":1}},
            "z\u{202e}":{"type":"string"}
        }});
        let result = signature(&schema);
        assert_eq!(result["output"], "unknown");
        assert_eq!(result["fields"][0]["required"], true);
        assert_eq!(result["fields"][0]["enum"], json!(["hello\"()"]));
        assert_eq!(result["fields"][1]["name"], "x\"()");
        assert_eq!(result["fields"][1]["required"], false);
        assert_eq!(result["fields"][1]["items"]["minimum"], 1);
        assert_eq!(result["truncated"], true);
        assert!(!result.to_string().contains("omit me"));
        let mut large = json!({"type":"object", "properties":{}, "required":["name9"], "additionalProperties":false});
        for n in 0..16 {
            large["properties"][format!("name{n}")] =
                json!({"enum":["\"".repeat(64), "猫".repeat(20)]});
        }
        let result = signature(&large);
        assert_eq!(result["fields"][0]["name"], "name9");
        assert_eq!(result["additionalProperties"], false);
        assert!(result.to_string().len() <= SIGNATURE_BYTES);
        assert!(
            result["fields"]
                .as_array()
                .is_some_and(|v| !v.is_empty() && v.len() <= SIGNATURE_FIELDS)
        );
        assert_eq!(result["truncated"], true);
    }

    #[test]
    fn storage_scans_keys_and_embedded_values_to_the_end() {
        assert!(allows_storage(
            &json!({"items":[{"id":1,"body":"line 1\n你好"},null,true]})
        ));
        assert!(allows_storage(&json!("x".repeat(300_000))));
        for key in [
            "pAsSwOrD",
            "P-A-S-S-W-O-R-D",
            "authHeader",
            "api-Key",
            "X_API_KEY",
            "clientSecret",
            "session_id",
            "set-cookie",
            "accessToken",
            "privateKey",
        ] {
            assert!(!allows_storage(&json!({"items":[{(key):false}]})));
        }
        for text in [
            "Bearer abc",
            "basic YWJj",
            "ghp_example",
            "sk-proj-example",
            "xoxb-example",
            "AKIAIOSFODNN7EXAMPLE",
            "-----BEGIN RSA PRIVATE KEY-----",
            "https://user:pw@example.invalid/",
            "abc?token=xyz",
            "eyJhbGciOiJ.test.test",
            "a@b.test",
            "{\"api_key\":\"test\"}",
            "invisible\u{200b}",
        ] {
            assert!(!allows_storage(&json!({"items":[null,{"body":text}]})));
        }
        assert!(!allows_storage(&json!(format!(
            "{} Bearer end",
            "x".repeat(300_000)
        ))));
        assert!(!allows_storage(&json!("x".repeat(4 * 1024 * 1024 + 1))));
    }
}
