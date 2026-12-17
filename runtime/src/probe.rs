//! One connection check. Persist a narrow, display-safe projection of the replies.
//! Raw protocol messages, user-supplied arguments and credentials stay out of the report.
use crate::{
    catalog, connectors,
    db::Store,
    hub::{agent, fingerprint, list, s},
};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Clone, Default)]
pub(crate) struct Progress(Arc<Mutex<Value>>);

impl Progress {
    pub fn read(&self) -> Value {
        self.0.lock().unwrap().clone()
    }
    fn publish(&self, value: Value) {
        *self.0.lock().unwrap() = value;
    }
    // The UI worker also services chat and the terminal. Never wait for a CLI there.
    pub fn start(store: &Store, id: String) -> Result<Self> {
        let home = store.home.clone();
        let state = Self::default();
        state.publish(json!({"state":"checking","steps":[]}));
        let writer = state.clone();
        std::thread::Builder::new()
            .name("agent-check".into())
            .spawn(move || {
                let outcome = Store::open(&home).and_then(|db| run(&db, &id, writer.clone()));
                writer.publish(outcome.unwrap_or_else(|e| json!({"error":e.to_string()})));
            })?;
        Ok(state)
    }
}

pub(crate) struct Report {
    progress: Progress,
    steps: Vec<Value>,
    current: Value,
    since: Instant,
}
impl Report {
    pub fn new(progress: Progress) -> Self {
        Self {
            progress,
            steps: vec![],
            current: Value::Null,
            since: Instant::now(),
        }
    }
    pub fn begin(&mut self, key: &str, command: impl AsRef<str>) {
        self.since = Instant::now();
        self.current = json!({"key":key,"command":command.as_ref()});
        self.progress
            .publish(json!({"state":"checking","steps":self.steps,"current":key}));
    }
    pub fn pass(&mut self, value: &str, output: Value, result: &str) {
        self.current["value"] = json!(value);
        self.evidence(output);
        self.finish(true, result);
    }
    pub fn evidence(&mut self, output: Value) {
        self.current["output"] = output;
    }
    fn finish(&mut self, ok: bool, result: &str) {
        self.current["ms"] = json!(self.since.elapsed().as_millis());
        self.current["ok"] = json!(ok);
        self.current["result"] = json!(result);
        self.steps.push(self.current.take());
    }
    pub fn catalog(&mut self, models: &mut Vec<Value>, optional: bool) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        models.retain(|m| !s(&m["id"]).trim().is_empty() && seen.insert(m["id"].clone()));
        for m in models.iter_mut() {
            if s(&m["title"]).trim().is_empty() {
                m["title"] = m["id"].clone();
            }
        }
        if !optional && models.is_empty() {
            self.evidence(json!({"count":0}));
            anyhow::bail!("未返回可用模型");
        }
        let ids: Vec<_> = models.iter().map(|m| &m["id"]).collect();
        let result = if ids.is_empty() {
            "未提供模型目录，使用工具默认模型".into()
        } else {
            format!("已核对模型标识，去重后共 {} 个模型", ids.len())
        };
        self.pass("", json!({"count":ids.len(),"models":ids}), &result);
        self.progress.publish(
            json!({"state":"checking","steps":self.steps,"current":"quota","models":models}),
        );
        Ok(())
    }
}

pub(crate) fn run(store: &Store, id: &str, progress: Progress) -> Result<Value> {
    let item = agent(&store.db, id)?;
    let path = Path::new(s(&item["path"]));
    let source = fingerprint(path, &item["args"]);
    let mut report = Report::new(progress);
    report.begin(
        "path",
        if path.as_os_str().is_empty() {
            "查找命令行入口"
        } else {
            "realpath / access(X_OK)"
        },
    );
    let checked = (|| -> Result<Value> {
        ensure!(path.is_absolute() && path.is_file(), "未找到命令行入口");
        let resolved = path.canonicalize().context("无法解析入口路径")?;
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::CString::new(resolved.as_os_str().as_bytes())?;
            // SAFETY: name owns a NUL-terminated path for the duration of access.
            ensure!(
                unsafe { libc::access(name.as_ptr(), libc::X_OK) } == 0,
                "当前用户没有执行权限"
            );
        }
        report.pass(
            path.file_name()
                .and_then(|x| x.to_str())
                .unwrap_or_default(),
            json!({"path":resolved,"executable":true}),
            "已定位可执行文件，当前用户有执行权限",
        );
        if crate::hub::native(id) {
            catalog::probe(id, path, &store.home, &mut report)
        } else {
            connectors::probe(&item, &mut report)
        }
    })();
    let mut cap = checked.unwrap_or_else(|e| {
        let reason = e.to_string();
        let state = if reason.contains("登录") {
            "login"
        } else {
            "blocked"
        };
        let issue = match reason.as_str() {
            "未找到命令行入口" => "missing",
            "未返回可用模型" => "models",
            "未找到 Node.js" => "node",
            "缺少 Claude Agent SDK" => "sdk",
            "不兼容的 ACP 版本" => "protocol",
            _ if reason.contains("超时") => "timeout",
            _ => state,
        };
        report.finish(false, &reason);
        json!({"state":state,"issue":issue,"reason":reason,"protocol":item["protocol"]})
    });
    cap["steps"] = json!(report.steps);
    if cap["state"] == "ready" && item["custom"] != true {
        cap["quotaAt"] = json!(crate::quota::now());
        if cap["quota"].is_null() && cap["balances"].is_null() && cap["quotaNote"].is_null() {
            cap["quotaNote"] = json!(match id {
                "codex" if cap["accountType"] != "ChatGPT" => "当前认证方式未使用 ChatGPT 订阅",
                "codex" => "account/rateLimits/read 未返回额度",
                "claude" => "Claude SDK 未返回订阅额度",
                "antigravity" => "agy usage --json 未返回分组额度",
                _ => "未返回额度",
            });
        }
    }
    if !path.is_file() {
        return Ok(cap);
    }
    let current = agent(&store.db, id)?;
    ensure!(
        source == fingerprint(Path::new(s(&current["path"])), &current["args"]),
        "入口已变更，请重新检查"
    );
    store.db.execute(
        "INSERT OR REPLACE INTO capabilities(id,source,doc) VALUES(?,?,?)",
        params![id, source, cap],
    )?;
    if cap["state"] == "ready" {
        store
            .db
            .execute("DELETE FROM quota_limits WHERE id=?", [id])?;
    }
    Ok(cap)
}

// Preserve explicit release metadata only. A version string is not a release date.
pub(crate) fn model(raw: &Value, id: Value, title: &Value, levels: Value) -> Value {
    let date = ["releaseDate", "release_date", "releasedAt", "released_at"]
        .iter()
        .find_map(|key| raw[*key].as_str().filter(|v| v.len() <= 40));
    // Only publish values accepted by both the single and team dispatch paths.
    let mut supported = Vec::new();
    for level in list(&levels) {
        let value = level
            .as_str()
            .unwrap_or_else(|| s(&level["reasoningEffort"]));
        if matches!(
            value,
            "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
        ) && !supported.contains(&value)
        {
            supported.push(value);
        }
    }
    let mut row = json!({"id":id,"title":title,"levels":supported,"releaseDate":date,
        "isDefault":raw["isDefault"].as_bool().unwrap_or(false)});
    if let Some(level) = ["defaultReasoningEffort", "defaultEffort"]
        .iter()
        .find_map(|key| raw[*key].as_str().filter(|v| supported.contains(v)))
    {
        row["defaultEffort"] = json!(level);
    }
    if let Some(window) = raw["contextWindow"].as_u64() {
        row["window"] = json!(window);
    }
    if let Some(inputs) = raw["inputModalities"].as_array() {
        row["modalities"] = json!(inputs.iter().filter_map(Value::as_str).collect::<Vec<_>>());
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_verified_steps_are_published_and_failure_keeps_previous_results() {
        let progress = Progress::default();
        let mut report = Report::new(progress.clone());
        report.begin("service", "start");
        assert_eq!(progress.read()["steps"], json!([]));
        report.pass("", json!({"stdin":"open"}), "已启动");
        report.begin("account", "account/read");
        let snapshot = progress.read();
        assert_eq!(snapshot["current"], "account");
        assert_eq!(snapshot["steps"][0]["ok"], true);
        report.evidence(json!({"account":null}));
        report.finish(false, "需要登录");
        assert_eq!(report.steps.len(), 2);
        assert_eq!(report.steps[1]["output"], json!({"account":null}));
        assert_eq!(report.steps[1]["ok"], false);
    }

    #[test]
    fn catalog_keeps_default_model_context_and_image_capabilities() {
        let raw = json!({"model":"a","displayName":"A","contextWindow":192000,
            "isDefault":true,"defaultReasoningEffort":"high","inputModalities":["text","image"],"releaseDate":"2026-12-03"});
        let row = model(
            &raw,
            raw["model"].clone(),
            &raw["displayName"],
            json!([{"reasoningEffort":"high"},"high","other"]),
        );
        assert_eq!(row["levels"], json!(["high"]));
        assert_eq!(row["defaultEffort"], "high");
        assert_eq!(row["isDefault"], true);
        assert_eq!(row["window"], 192000);
        assert_eq!(row["modalities"], json!(["text", "image"]));
        assert_eq!(row["releaseDate"], "2026-12-03");
    }

    #[test]
    fn deduplicates_by_model_id_and_only_uses_explicit_release_dates() {
        let mut report = Report::new(Default::default());
        report.begin("models", "model/list");
        let mut rows = vec![
            model(
                &json!({"release_date":"2026-02-01"}),
                json!("a"),
                &json!("A"),
                json!([]),
            ),
            model(&json!({}), json!("a"), &json!("A"), json!([])),
            model(&json!({}), json!(""), &json!("empty"), json!([])),
            model(&json!({}), json!("b-20260301"), &Value::Null, json!([])),
        ];
        report.catalog(&mut rows, false).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["releaseDate"], "2026-02-01");
        assert_eq!(rows[1]["title"], "b-20260301");
        assert!(rows[1]["releaseDate"].is_null());
        assert_eq!(report.steps[0]["output"]["count"], 2);
        report.begin("models", "session/new");
        report.catalog(&mut vec![], true).unwrap();
        report.begin("models", "model/list");
        assert!(report.catalog(&mut vec![], false).is_err());
    }
}
