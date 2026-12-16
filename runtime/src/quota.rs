//! Read-only plan snapshots. Never substitute transcript tokens or context size for a plan limit.
use crate::hub::{list, s};
use serde_json::{Value, json};
use std::{
    env,
    io::{Read, Write},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| s(v).parse().ok())
        .filter(|x| x.is_finite() && *x >= 0.)
}

fn reset(v: &Value) -> Value {
    for key in [
        "resetTime",
        "reset_time",
        "resetAt",
        "resetsAt",
        "reset_at",
        "resets_at",
        "reset",
    ] {
        let t = &v[key];
        if let Some(unix) = t.as_u64().or_else(|| s(t).parse().ok()) {
            return json!(if unix > 100_000_000_000 {
                unix / 1000
            } else {
                unix
            });
        }
        let iso = s(t);
        if (10..=40).contains(&iso.len())
            && iso
                .bytes()
                .all(|b| b.is_ascii_digit() || b"-+.TZ:".contains(&b))
        {
            return json!(iso);
        }
    }
    for key in [
        "resetInSec",
        "resetInSeconds",
        "reset_in_sec",
        "reset_in",
        "resetIn",
        "ttl",
    ] {
        if let Some(seconds) = v[key]
            .as_u64()
            .or_else(|| s(&v[key]).parse().ok())
            .filter(|n| *n <= 366 * 86400)
        {
            return json!(now() + seconds);
        }
    }
    Value::Null
}

// A calendar month is not a fixed number of minutes.
const MONTH: u64 = 0;
#[derive(Default)]
struct Windows(Vec<Value>);
impl Windows {
    fn add(&mut self, data: &Value, minutes: u64, remaining: f64, group: &str) {
        if !remaining.is_finite()
            || remaining > 100.
            || data["disabled"] == true
            || data["enabled"] == false
        {
            return;
        }
        let group = group.trim();
        if group.chars().count() > 64 || group.chars().any(char::is_control) {
            return;
        }
        let next = json!({"minutes":minutes,"remaining":remaining.max(0.).round() as u64,"group":group,"reset":reset(data)});
        if let Some(prev) = self
            .0
            .iter_mut()
            .find(|p| p["minutes"] == minutes && p["group"] == group)
        {
            // A legacy Kimi counter may refer to the previous period. Prefer
            // the new API's reading unless both describe the same window.
            if !prev["reset"].is_null() && prev["reset"] != next["reset"] {
                return;
            }
            if next["remaining"].as_u64() < prev["remaining"].as_u64() {
                *prev = next
            } else if prev["reset"].is_null() {
                prev["reset"] = next["reset"].clone();
            }
        } else if self.0.len() < 32 {
            self.0.push(next)
        }
    }
    fn apply(mut self, cap: &mut Value) {
        self.0.sort_by_key(|row| match row["minutes"].as_u64() {
            Some(0) => u64::MAX,
            other => other.unwrap_or_default(),
        });
        if !self.0.is_empty() {
            cap["quota"] = Value::Array(self.0)
        }
    }
}

pub fn codex(cap: &mut Value, reply: &Value) {
    let mut rows = Windows::default();
    let mut add = |snapshot: &Value, group: &str| {
        for key in ["primary", "secondary"] {
            let item = &snapshot[key];
            if let (Some(minutes @ 1..=525600), Some(used)) = (
                item["windowDurationMins"].as_u64(),
                number(&item["usedPercent"]),
            ) {
                rows.add(item, minutes, 100. - used, group);
            }
        }
    };
    let default = &reply["rateLimits"];
    add(default, "");
    if let Some(by_id) = reply["rateLimitsByLimitId"].as_object() {
        for (id, snapshot) in by_id {
            if id == "codex" || id == s(&default["limitId"]) {
                add(snapshot, "");
            } else {
                let name = s(&snapshot["limitName"]).trim();
                add(snapshot, if name.is_empty() { id } else { name });
            }
        }
    }
    rows.apply(cap);
}

pub fn claude(cap: &mut Value, usage: &Value) {
    let mut rows = Windows::default();
    for item in list(&usage["windows"]) {
        if let (Some(minutes @ (MONTH | 300 | 10080)), Some(remaining)) =
            (item["minutes"].as_u64(), number(&item["remaining"]))
        {
            rows.add(item, minutes, remaining, s(&item["group"]));
        }
    }
    rows.apply(cap);
}

pub fn antigravity(cap: &mut Value, reply: &Value) {
    let data = if reply.get("command").is_some() {
        if reply["status"] != "SUCCESS" || reply["command"]["name"] != "usage" {
            return;
        }
        &reply["command"]["data"]
    } else if reply.get("status").is_some() {
        return;
    } else {
        reply
            .get("response")
            .or_else(|| reply.get("summary"))
            .unwrap_or(reply)
    };
    let mut rows = Windows::default();
    for group in list(&data["groups"]) {
        let label = ["display_name", "displayName", "name"]
            .iter()
            .find_map(|k| group[*k].as_str())
            .unwrap_or_default();
        if label.trim().is_empty() || group["disabled"] == true || group["enabled"] == false {
            continue;
        }
        for item in list(&group["buckets"]) {
            let minutes = match s(&item["window"]) {
                "weekly" | "7d" => 10080,
                "5h" => 300,
                _ => continue,
            };
            let nested = &item["remaining"];
            let value = [
                &item["remaining_fraction"],
                &item["remainingFraction"],
                &nested["remaining_fraction"],
                &nested["remainingFraction"],
            ]
            .into_iter()
            .find_map(number)
            .or_else(|| {
                matches!(
                    s(&nested["case"]),
                    "remainingFraction" | "remaining_fraction"
                )
                .then(|| number(&nested["value"]))
                .flatten()
            });
            if let Some(frac) = value.filter(|f| *f <= 1.) {
                rows.add(item, minutes, frac * 100., label)
            }
        }
    }
    rows.apply(cap);
}

fn from_counts(v: &Value) -> Option<f64> {
    let limit = number(&v["limit"]).filter(|n| *n > 0.)?;
    let left = number(&v["remaining"]).or_else(|| number(&v["used"]).map(|n| limit - n))?;
    Some(100. * left / limit)
}

fn kimi(cap: &mut Value, reply: &Value) {
    let mut rows = Windows::default();
    for (key, mins) in [
        ("limit_5h", 300),
        ("limit_7d", 10080),
        ("limit_month_total", MONTH),
    ] {
        let pool = &reply["usages"][key];
        if let Some(used) = number(&pool["used_ratio"]).or_else(|| number(&pool["usedRatio"])) {
            rows.add(pool, mins, 100. * (1. - used), "");
        }
    }
    let weekly = &reply["usage"];
    if let Some(left) = from_counts(weekly) {
        rows.add(weekly, 10080, left, "")
    }
    for item in list(&reply["limits"]) {
        let detail = item.get("detail").unwrap_or(item);
        let window = &item["window"];
        let unit = match s(&window["timeUnit"]).trim_start_matches("TIME_UNIT_") {
            "MINUTE" => 1,
            "HOUR" => 60,
            "DAY" => 1440,
            _ => continue,
        };
        let Some(length) =
            number(&window["duration"]).filter(|v| v.fract() == 0. && *v >= 1. && *v <= 525600.)
        else {
            continue;
        };
        if let Some(left) = from_counts(detail) {
            rows.add(detail, length as u64 * unit, left, "")
        }
    }
    rows.apply(cap);
}

fn opencode(cap: &mut Value, reply: &Value) {
    let mut rows = Windows::default();
    for (key, mins) in [("rolling", 300), ("weekly", 10080), ("monthly", MONTH)] {
        let meter = &reply["usage"][key];
        let percent = [
            "usagePercent",
            "usedPercent",
            "percentUsed",
            "usage_percent",
            "used_percent",
            "percent",
        ]
        .iter()
        .find_map(|k| number(&meter[*k]));
        if let Some(left) = percent.map(|n| 100. - n).or_else(|| from_counts(meter)) {
            rows.add(meter, mins, left, "");
        }
    }
    rows.apply(cap);
}

fn deepseek(cap: &mut Value, reply: &Value) {
    let mut balances = vec![];
    for item in list(&reply["balance_infos"]) {
        let currency = s(&item["currency"]);
        if !matches!(currency, "CNY" | "USD") {
            continue;
        }
        if let Some(amount) = number(&item["total_balance"])
            && !balances.iter().any(|b: &Value| b["currency"] == currency)
        {
            balances.push(json!({"currency":currency,"amount":amount}));
        }
    }
    if !balances.is_empty() {
        cap["balances"] = Value::Array(balances);
        cap["balanceAvailable"] = reply["is_available"].as_bool().into();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Provider {
    Kimi,
    OpenCode,
    DeepSeek,
}

impl Provider {
    fn config(self, model: &Value) -> Option<(&'static str, String)> {
        let (url, names): (&str, &[&str]) = match self {
            Provider::Kimi => {
                if env::var_os("KIMI_OAUTH_HOST").is_some()
                    || env::var_os("KIMI_CODE_OAUTH_HOST").is_some()
                {
                    return None;
                }
                let base = env::var("KIMI_CODE_BASE_URL").unwrap_or_default();
                let url = match base.trim_end_matches('/') {
                    "" | "https://api.kimi.com/coding/v1" => {
                        "https://api.kimi.com/coding/v1/usages"
                    }
                    "https://api.kimi.ai/coding/v1" => "https://api.kimi.ai/coding/v1/usages",
                    _ => return None,
                };
                if !model.is_null() && !url.starts_with(s(&model["baseUrl"]).trim_end_matches('/'))
                {
                    return None;
                }
                (url, &["KIMI_CODE_API_KEY"])
            }
            Provider::OpenCode => {
                if env::var_os("OPENCODE_BASE_URL").is_some()
                    || env::var_os("OPENCODE_API_BASE_URL").is_some()
                {
                    return None;
                }
                (
                    "https://opencode.ai/zen/go/v1/usage",
                    &["OPENCODE_GO_API_KEY", "OPENCODE_API_KEY"],
                )
            }
            Provider::DeepSeek => {
                if let Ok(host) = env::var("DEEPSEEK_BASE_URL")
                    && !matches!(
                        host.trim_end_matches('/'),
                        "https://api.deepseek.com" | "https://api.deepseek.com/v1"
                    )
                {
                    return None;
                }
                (
                    "https://api.deepseek.com/user/balance",
                    &["DEEPSEEK_API_KEY"],
                )
            }
        };
        let key = names
            .iter()
            .find_map(|k| env::var(k).ok().filter(|s| !s.is_empty()))?;
        if key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        Some((url, key))
    }
    fn read(url: &str, key: &str) -> Option<Value> {
        // Pinned origin, no redirects or curlrc. Headers travel over stdin only.
        let mut child = Command::new("/usr/bin/curl")
            .env_clear()
            .args([
                "-q",
                "--fail",
                "--silent",
                "--proto",
                "=https",
                "--connect-timeout",
                "2",
                "--max-time",
                "4",
                "--max-filesize",
                "1048576",
                "--header",
                "@-",
                "--header",
                "Accept: application/json",
                url,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let sent = child
            .stdin
            .take()
            .is_some_and(|mut stdin| writeln!(stdin, "Authorization: Bearer {key}").is_ok());
        let mut body = Vec::new();
        let read = child.stdout.take()?.take(1_048_577).read_to_end(&mut body);
        let ok = child.wait().ok()?.success();
        if !sent || !ok || read.is_err() || body.len() > 1_048_576 {
            return None;
        }
        serde_json::from_slice(&body).ok()
    }
    fn parse(self, cap: &mut Value, data: &Value) {
        match self {
            Self::Kimi => kimi(cap, data),
            Self::OpenCode => opencode(cap, data),
            Self::DeepSeek => deepseek(cap, data),
        }
        if cap["quota"].is_array() || cap["balances"].is_array() {
            cap["quotaSource"] = json!(match self {
                Self::Kimi => "Kimi Code",
                Self::OpenCode => "OpenCode Go",
                Self::DeepSeek => "DeepSeek",
            });
        }
    }
}

fn provider(id: &str, model: &Value) -> Option<Provider> {
    Some(match id {
        "kimi" => Provider::Kimi,
        "opencode" => Provider::OpenCode,
        "dsh" => Provider::DeepSeek,
        // Only the active Pi provider is relevant. Never use a catalog entry to infer the account.
        "pi" => match (
            s(&model["provider"]),
            s(&model["baseUrl"]).trim_end_matches('/'),
        ) {
            ("deepseek", "https://api.deepseek.com" | "https://api.deepseek.com/v1") => {
                Provider::DeepSeek
            }
            (
                "kimi-coding",
                "https://api.kimi.com/coding"
                | "https://api.kimi.com/coding/v1"
                | "https://api.kimi.ai/coding"
                | "https://api.kimi.ai/coding/v1",
            ) => Provider::Kimi,
            ("opencode-go", "https://opencode.ai/zen/go/v1" | "https://opencode.ai/zen/go") => {
                Provider::OpenCode
            }
            _ => return None,
        },
        _ => return None,
    })
}

pub fn external(cap: &mut Value, id: &str, model: &Value) {
    let Some(source) = provider(id, model) else {
        if id == "pi" {
            cap["quotaNote"] = json!("当前服务商或地址不支持额度查询");
        }
        return;
    };
    if env::var_os("LEGATO_LOOPBACK_ONLY").is_some() {
        cap["quotaNote"] = json!("离线模式，已跳过");
        return;
    }
    let Some((url, key)) = source.config(model) else {
        cap["quotaNote"] = json!(match source {
            Provider::Kimi => "需要官方服务地址和 KIMI_CODE_API_KEY",
            Provider::OpenCode => "需要 OpenCode Go 地址和 OPENCODE_GO_API_KEY 或 OPENCODE_API_KEY",
            Provider::DeepSeek => "需要官方服务地址和 DEEPSEEK_API_KEY",
        });
        return;
    };
    if let Some(data) = Provider::read(url, &key) {
        source.parse(cap, &data)
    }
    if cap["quotaSource"].is_null() {
        cap["quotaNote"] = json!("服务商未返回可用的额度数据");
    }
}

// Standalone CLI responses can span lines, and an unauthenticated CLI may
// return a useful JSON response with a non-zero exit status.
pub fn command_json(cmd: &mut Command, timeout: std::time::Duration) -> anyhow::Result<Value> {
    use std::io::Seek;
    let mut output = tempfile::tempfile()?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(output.try_clone()?)
        .spawn()?;
    let start = std::time::Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() >= timeout || output.metadata()?.len() > 1_048_576 {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("本机查询超时或返回过大")
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    anyhow::ensure!(output.metadata()?.len() <= 1_048_576, "本机查询返回过大");
    output.rewind()?;
    Ok(serde_json::from_reader(output.take(1_048_576))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_deduplicates_the_default_plan_and_keeps_independent_limits() {
        let mut cap = json!({});
        let plan = json!({"limitId":"codex",
            "primary":{"windowDurationMins":300,"usedPercent":22,"resetsAt":12345,"extra":"private"},
            "secondary":{"windowDurationMins":10080,"usedPercent":101}});
        codex(
            &mut cap,
            &json!({"rateLimits":plan, "rateLimitsByLimitId":{
                "codex":plan,"spark":{"limitName":"Spark","primary":{"windowDurationMins":300,"usedPercent":1}}
            }}),
        );
        assert_eq!(
            cap["quota"],
            json!([
                {"minutes":300,"remaining":78,"reset":12345,"group":""},
                {"minutes":300,"remaining":99,"reset":null,"group":"Spark"},
                {"minutes":10080,"remaining":0,"reset":null,"group":""}
            ])
        );
    }
    #[test]
    fn claude_only_accepts_known_periods_and_display_fields() {
        let mut cap = json!({});
        claude(
            &mut cap,
            &json!({"windows":[
                {"minutes":10080,"remaining":13,"group":"Opus","reset":1800000000000_u64},
                {"minutes":10080,"remaining":12,"group":"Opus","reset":1800000000,"private":true},
                {"minutes":300,"remaining":0},{"minutes":300,"group":"unknown","remaining":101},
                {"minutes":60,"remaining":2},{"minutes":300,"group":"bad\nlabel","remaining":2}
            ]}),
        );
        assert_eq!(
            cap["quota"],
            json!([
                {"minutes":300,"remaining":0,"group":"","reset":null},
                {"minutes":10080,"remaining":12,"group":"Opus","reset":1800000000}
            ])
        );
    }
    #[test]
    fn antigravity_preserves_model_groups_and_ignores_disabled_or_invalid_buckets() {
        let mut cap = json!({});
        let mut report = json!({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
            {"name":"Gemini","buckets":[
                {"window":"weekly","remaining_fraction":0.86,"reset_time":"2026-09-17T18:40:27Z"},
                {"window":"5h","remainingFraction":0.2,"disabled":true}]},
            {"displayName":"Other","buckets":[
                {"window":"5h","remaining":{"case":"remainingFraction","value":0.14}},
                {"window":"weekly","remaining_fraction":1.01}]}
        ]}}});
        antigravity(&mut cap, &report);
        assert_eq!(
            cap["quota"],
            json!([
                {"minutes":300,"remaining":14,"group":"Other","reset":null},
                {"minutes":10080,"remaining":86,"group":"Gemini","reset":"2026-09-17T18:40:27Z"}
            ])
        );
        let mut absent = json!({});
        report["command"]["name"] = json!("models");
        antigravity(&mut absent, &report);
        assert_eq!(absent, json!({}));
    }
    #[test]
    fn kimi_merges_legacy_counters_only_with_the_same_period() {
        let mut cap = json!({});
        Provider::Kimi.parse(&mut cap,&json!({
            "usages":{"limit_5h":{"used_ratio":0},"limit_7d":{"used_ratio":0.125,"reset_time":"2026-10-07T00:00:00Z"},
                "limit_month_total":{"used_ratio":1.05}},
            "usage":{"limit":"100","used":"81","resetTime":"2026-10-01T00:00:00Z"},
            "limits":[{"window":{"duration":300,"timeUnit":"TIME_UNIT_MINUTE"},
                "detail":{"limit":"20","remaining":"15"}}]
        }));
        assert_eq!(
            cap["quota"],
            json!([
                {"minutes":300,"remaining":75,"group":"","reset":null},
                {"minutes":10080,"remaining":88,"group":"","reset":"2026-10-07T00:00:00Z"},
                {"minutes":0,"remaining":0,"group":"","reset":null}
            ])
        );
        assert_eq!(cap["quotaSource"], "Kimi Code");
    }
    #[test]
    fn opencode_one_means_one_percent_used() {
        let mut cap = json!({});
        let before = now();
        Provider::OpenCode.parse(&mut cap,&json!({"usage":{
            "rolling":{"usagePercent":1,"resetInSec":90},"weekly":{"usagePercent":50},"monthly":{"usagePercent":100}
        }}));
        assert_eq!(cap["quota"][0]["remaining"], 99);
        assert!((before + 90..=now() + 90).contains(&cap["quota"][0]["reset"].as_u64().unwrap()));
        assert_eq!(cap["quota"][1]["remaining"], 50);
        assert_eq!(cap["quota"][2]["minutes"], MONTH);
        assert_eq!(cap["quota"][2]["remaining"], 0);
        assert_eq!(cap["quotaSource"], "OpenCode Go");
    }
    #[test]
    fn deepseek_never_adds_different_currencies_or_converts_to_percent() {
        let mut cap = json!({});
        Provider::DeepSeek.parse(
            &mut cap,
            &json!({"is_available":false,"balance_infos":[
                {"currency":"CNY","total_balance":"0.00"},{"currency":"USD","total_balance":"1.23"},
                {"currency":"USD","total_balance":"4"},{"currency":"EUR","total_balance":5}
            ]}),
        );
        assert_eq!(
            cap,
            json!({"quotaSource":"DeepSeek","balanceAvailable":false,
            "balances":[{"currency":"CNY","amount":0.0},{"currency":"USD","amount":1.23}]})
        );
    }
    #[test]
    fn pi_requires_a_matching_provider_and_official_endpoint() {
        let model = json!({"provider":"deepseek","baseUrl":"https://api.deepseek.com/v1/"});
        assert_eq!(provider("pi", &model), Some(Provider::DeepSeek));
        assert_eq!(provider("acp-custom", &model), None);
        assert_eq!(
            provider(
                "pi",
                &json!({"provider":"deepseek","baseUrl":"https://api.deepseek.com.invalid"})
            ),
            None
        );
        assert_eq!(
            provider(
                "pi",
                &json!({"provider":"other","baseUrl":"https://api.deepseek.com"})
            ),
            None
        );
        assert_eq!(provider("pi", &Value::Null), None);
    }
    #[test]
    fn unknown_or_unavailable_usage_does_not_affect_a_working_connection() {
        let mut cap = json!({"state":"ready"});
        let data = json!({"usage":{"totalTokens":100},"message":"private","error":401});
        for source in [Provider::DeepSeek, Provider::Kimi, Provider::OpenCode] {
            source.parse(&mut cap, &data);
        }
        antigravity(&mut cap, &data);
        claude(&mut cap, &data);
        codex(&mut cap, &data);
        assert_eq!(cap, json!({"state":"ready"}));
    }
}
