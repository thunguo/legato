//! Opt-in API connections. Persist public routing metadata only. HTTPS, no redirects,
//! no credentials in argv, diagnostics, model prompts or project preferences.
use crate::{
    db::Store,
    delivery::digest,
    hub::{list, s},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
};
type Vault = Mutex<HashMap<String, (Value, String)>>;
static TOKENS: OnceLock<Vault> = OnceLock::new();
fn encode(t: &str) -> String {
    t.bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || b"-._~".contains(&c) {
                (c as char).to_string()
            } else {
                format!("%{c:02X}")
            }
        })
        .collect()
}
fn host_of(c: &Value) -> Result<String> {
    let host = s(&c["host"]);
    let repo = s(&c["repo"]);
    let gh = c["provider"] == "github";
    ensure!(gh || c["provider"] == "gitlab", "请选择托管平台");
    ensure!(
        !host.is_empty()
            && host.len() <= 256
            && !host.starts_with(['-', '.'])
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
            && (!gh || host == "github.com" || cfg!(test) && host.starts_with("127.0.0.1:")),
        "填写主机名，可带 HTTPS 端口"
    );
    let count = repo.split('/').count();
    ensure!(
        count >= 2
            && (!gh || count == 2)
            && repo.len() < 512
            && repo.split('/').all(|x| !x.is_empty()
                && x != "."
                && x != ".."
                && x.chars().all(|a| a.is_alphanumeric() || "-_.".contains(a))),
        "仓库格式为 命名空间/项目"
    );
    if cfg!(test) && gh && host.starts_with("127.0.0.1:") {
        return Ok(format!("http://{host}/repos/{repo}"));
    }
    if gh {
        return Ok(format!("https://api.github.com/repos/{repo}"));
    }
    let mut scheme = "https";
    if cfg!(test) && host.starts_with("127.0.0.1:") {
        scheme = "http";
    }
    Ok(format!(
        "{scheme}://{host}/api/v4/projects/{}",
        encode(repo)
    ))
}
struct Api {
    base: String,
    gh: bool,
    token: String,
}
impl Api {
    fn call(&self, suffix: &str, post: Option<Value>) -> Result<Value> {
        let url = if suffix == "@user" {
            if self.gh {
                format!("{}/user", self.base.split("/repos/").next().unwrap())
            } else {
                format!("{}/user", self.base.split("/projects/").next().unwrap())
            }
        } else {
            format!("{}{suffix}", self.base)
        };
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.args([
            "-q",
            "--globoff",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "7",
            "--max-time",
            "24",
            "--max-filesize",
            "4194304",
            "--write-out",
            "\n%{response_code}",
            "--config",
            "-",
            "--header",
            "Accept: application/json",
        ]);
        let mut config = String::new();
        if !self.token.is_empty() {
            ensure!(
                self.token.len() <= 4096
                    && self
                        .token
                        .bytes()
                        .all(|c| c.is_ascii_graphic() && !b"\"\\".contains(&c)),
                "访问令牌格式无效"
            );
            let header = if self.gh {
                "Authorization: Bearer"
            } else {
                "PRIVATE-TOKEN:"
            };
            config += &format!("header = \"{header} {}\"\n", self.token);
        }
        if let Some(data) = post {
            let body = data.to_string().replace('\\', "\\\\").replace('"', "\\\"");
            config +=
                &format!("header = \"Content-Type: application/json\"\ndata-binary = \"{body}\"\n");
        }
        let mut child = cmd
            .arg(url)
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(config.as_bytes())?;
        let result = child.wait_with_output()?;
        ensure!(
            result.status.success(),
            "远端响应不完整，请检查连接或响应大小"
        );
        let text = String::from_utf8(result.stdout)?;
        let (body, status) = text.rsplit_once('\n').context("缺少响应状态")?;
        ensure!(
            status.starts_with('2'),
            "远端返回 HTTP {status}，请检查目标、令牌和访问范围"
        );
        serde_json::from_str(body).context("远端数据无效")
    }
    fn get(&self, u: &str) -> Result<Value> {
        self.call(u, None)
    }
    fn identity(&self) -> Result<String> {
        let x = self.get("@user")?;
        let user = s(if self.gh { &x["login"] } else { &x["username"] });
        ensure!(!user.is_empty(), "未识别远端身份");
        Ok(user.to_owned())
    }
    fn pulls(&self) -> &str {
        if self.gh { "/pulls" } else { "/merge_requests" }
    }
    fn sha(&self, p: &Value) -> String {
        s(if self.gh {
            &p["head"]["sha"]
        } else {
            &p["sha"]
        })
        .to_owned()
    }
    fn comments(&self, path: &str, issue: bool) -> Result<Vec<Value>> {
        if self.gh {
            let rows = self.get(&format!("{path}/comments?per_page=100"))?;
            return Ok(list(&rows).iter().map(|n|json!({"id":n["id"],"thread":n["in_reply_to_id"].as_i64().or(n["id"].as_i64()),"author":n["user"]["login"],"body":n["body"],"path":n["path"],"line":n["line"],"stale":!issue&&n["line"].is_null()&&!n["path"].is_null()&&n["subject_type"]!="file"})).collect());
        }
        let mut out = vec![];
        for d in list(&self.get(&format!("{path}/discussions?per_page=100"))?) {
            for n in list(&d["notes"]) {
                if n["system"] != true {
                    out.push(json!({"id":n["id"],"thread":d["id"],"author":n["author"]["username"],"body":n["body"],"path":n["position"]["new_path"],"line":n["position"]["new_line"]}));
                }
            }
        }
        Ok(out)
    }
    fn checks(&self, path: &str, sha: &str) -> Result<Vec<Value>> {
        ensure!(
            !sha.is_empty() && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "未发现可检查提交"
        );
        if self.gh {
            let result = self.get(&format!("/commits/{sha}/check-runs?per_page=100"))?;
            return Ok(list(&result["check_runs"]).iter().map(|n|json!({"name":n["name"],"state":n["conclusion"].as_str().or(n["status"].as_str()),"summary":n["output"]["summary"],"url":n["html_url"]})).collect());
        }
        let pipes = self.get(&format!("{path}/pipelines?per_page=30"))?;
        let Some(p) = list(&pipes).iter().find(|p| p["sha"] == sha) else {
            return Ok(vec![]);
        };
        let id = p["id"].as_u64().context("缺少流水线编号")?;
        let jobs = self.get(&format!("/pipelines/{id}/jobs?per_page=100"))?;
        Ok(list(&jobs).iter().map(|j|json!({"name":j["name"],"state":j["status"],"summary":j["failure_reason"],"url":j["web_url"]})).collect())
    }
    fn detail(&self, id: u64, issue: bool) -> Result<Value> {
        let path = format!("{}/{id}", if issue { "/issues" } else { self.pulls() });
        let d = self.get(&path)?;
        let sha = self.sha(&d);
        let notes = self.comments(&path, issue)?;
        let mut warning = String::new();
        let mut checks = vec![];
        let mut patch = String::new();
        if !issue {
            match self.checks(&path, &sha) {
                Ok(x) => checks = x,
                Err(e) => warning = format!("CI 未知 · {e}"),
            }
            let files = self.get(&format!(
                "{path}/{}?per_page=100",
                if self.gh { "files" } else { "diffs" }
            ))?;
            for f in list(&files) {
                let (name, body) = if self.gh {
                    (&f["filename"], &f["patch"])
                } else {
                    (&f["new_path"], &f["diff"])
                };
                patch += &format!(
                    "\n--- {}\n{}\n",
                    s(name),
                    body.as_str().unwrap_or("[未提供文本补丁]")
                );
            }
            if list(&files).len() >= 100 {
                patch += "\n[只读取了前 100 个文件]"
            }
        }
        Ok(
            json!({"id":id,"title":d["title"],"body":if self.gh{&d["body"]}else{&d["description"]},"sha":sha,"base":if self.gh{&d["base"]["ref"]}else{&d["target_branch"]},"url":if self.gh{&d["html_url"]}else{&d["web_url"]},"comments":notes,"checks":checks,"warning":warning,"patch":patch}),
        )
    }
    fn ref_sha(&self, b: &str) -> Result<String> {
        ensure!(
            !b.trim().is_empty() && b.len() <= 240 && !b.contains(char::is_control),
            "分支名称为空或过长"
        );
        let response = self.get(&format!(
            "{}/{}",
            if self.gh {
                "/branches"
            } else {
                "/repository/branches"
            },
            encode(b)
        ))?;
        let id = s(if self.gh {
            &response["commit"]["sha"]
        } else {
            &response["commit"]["id"]
        });
        ensure!(!id.is_empty(), "远端分支没有提交");
        Ok(id.into())
    }
}
fn config(db: &Store, path: &str) -> Result<Value> {
    Ok(db
        .db
        .query_row(
            "SELECT forge FROM delivery_projects WHERE root=? AND forge IS NOT NULL",
            [path],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(Value::Null))
}
pub fn handle(db: &Store, root: &Path, _sid: i64, v: &Value) -> Result<Value> {
    let path = root.to_str().context("目录名需 UTF-8")?;
    let op = s(&v["action"]);
    let mut config = config(db, path)?;
    let vault = TOKENS.get_or_init(Default::default);
    let key = format!("{:?}\n{path}", db.home);
    if op == "connect" {
        let c = &v["config"];
        let proposed = json!({"provider":c["provider"],"host":s(&c["host"]).trim(),"repo":s(&c["repo"]).trim().trim_end_matches(".git")});
        let base = host_of(&proposed)?;
        let api = Api {
            base,
            gh: c["provider"] == "github",
            token: s(&v["token"]).trim().into(),
        };
        let project = api.get("")?;
        let identity = if api.token.is_empty() {
            "公开只读".to_string()
        } else {
            api.identity()?
        };
        config = proposed;
        config["default"] = project["default_branch"].clone();
        config["account"] = json!(identity);
        db.db.execute("INSERT INTO delivery_projects(root,forge) VALUES(?,?) ON CONFLICT(root) DO UPDATE SET forge=excluded.forge",params![path,config])?;
        vault
            .lock()
            .unwrap()
            .insert(key.clone(), (config.clone(), api.token));
    }
    if op == "disconnect" {
        vault.lock().unwrap().remove(&key);
        db.db.execute(
            "UPDATE delivery_projects SET forge=NULL WHERE root=?",
            [path],
        )?;
        return Ok(Value::Null);
    }
    let token = vault
        .lock()
        .unwrap()
        .get(&key)
        .filter(|(c, _)| *c == config)
        .map(|(_, t)| t.clone())
        .unwrap_or_default();
    if matches!(op, "config" | "connect") {
        if !config.is_null() {
            config["authenticated"] = json!(!token.is_empty());
        }
        return Ok(config);
    }
    ensure!(
        !config.is_null()
            && v["config"]["repo"] == config["repo"]
            && v["config"]["host"] == config["host"]
            && v["config"]["provider"] == config["provider"]
            && v["config"]["account"] == config["account"],
        "连接已变化，请重新打开"
    );
    let api = Api {
        base: host_of(&config)?,
        gh: config["provider"] == "github",
        token,
    };
    let issue = v["issue"] == true;
    let id = v["id"].as_u64().unwrap_or(0);
    match op {
        "list" => {
            let page = v["page"].as_u64().unwrap_or(1).max(1);
            let result = api.get(&format!(
                "{}?state={}&per_page=30&page={page}",
                if issue { "/issues" } else { api.pulls() },
                if api.gh { "open" } else { "opened" }
            ))?;
            let items: Vec<_> = list(&result)
                .iter()
                .filter(|n| !issue || n["pull_request"].is_null())
                .map(|n| json!({"id":if api.gh{&n["number"]}else{&n["iid"]},"title":n["title"]}))
                .collect();
            Ok(json!({"items":items,"next":list(&result).len()==30}))
        }
        "detail" => api.detail(id, issue),
        "session" => {
            ensure!(id > 0, "请选择来源");
            db.create(
                &format!(
                    "{} · {} #{id} · {}",
                    s(&config["repo"]),
                    if issue {
                        "Issue"
                    } else if api.gh {
                        "PR"
                    } else {
                        "MR"
                    },
                    s(&v["title"]).chars().take(80).collect::<String>()
                ),
                Some(root),
            )
        }
        "create" | "reply" => {
            ensure!(
                !api.token.is_empty() && api.identity()? == config["account"],
                "请重新核对发送身份"
            );
            let body = s(&v["body"]).trim();
            ensure!(!body.is_empty() && body.len() < 65536, "正文为空或过长");
            let version;
            let exists;
            let (url, data) = if op == "create" {
                let title = s(&v["title"]).trim();
                let head = s(&v["head"]);
                let base = s(&v["base"]);
                ensure!(
                    !title.is_empty() && head != base,
                    "请输入标题，检查源和目标分支"
                );
                let h = api.ref_sha(head)?;
                let b = api.ref_sha(base)?;
                version = format!("{head} {h}\n→ {base} {b}");
                let looking = api.get(&format!(
                    "{}?state={}&per_page=100",
                    api.pulls(),
                    if api.gh { "open" } else { "opened" }
                ))?;
                exists = list(&looking).iter().any(|r| {
                    if api.gh {
                        r["head"]["ref"] == head && r["base"]["ref"] == base
                    } else {
                        r["source_branch"] == head && r["target_branch"] == base
                    }
                });
                (
                    api.pulls().to_owned(),
                    if api.gh {
                        json!({"head":head,"base":base,"title":title,"body":body})
                    } else {
                        json!({"source_branch":head,"target_branch":base,"title":title,"description":body})
                    },
                )
            } else {
                let path = format!("{}/{id}", api.pulls());
                let sha = api.sha(&api.get(&path)?);
                ensure!(
                    !sha.is_empty() && v["sha"] == sha,
                    "远端已变化，请刷新后重新核对"
                );
                let comments = api.comments(&path, false)?;
                let c = comments
                    .iter()
                    .find(|n| n["id"] == v["comment"] && n["stale"] != true)
                    .context("评论已过期，请刷新")?;
                let thread = c["thread"]
                    .as_u64()
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| s(&c["thread"]).to_string());
                ensure!(!thread.is_empty(), "讨论编号无效");
                exists = comments.iter().any(|n| {
                    n["thread"] == c["thread"]
                        && n["author"] == config["account"]
                        && n["body"] == body
                });
                version = format!("#{id} · {sha} · {thread} · {}", s(&c["body"]));
                (
                    if api.gh {
                        format!("{path}/comments/{}/replies", encode(&thread))
                    } else {
                        format!("{path}/discussions/{}/notes", encode(&thread))
                    },
                    json!({"body":body}),
                )
            };
            ensure!(!exists, "远端已存在相同目标或回复，请刷新核对");
            let key = digest(
                root,
                &format!("{} {url} {data} {} {version}", api.base, config["account"]),
            )?;
            if v["stamp"].is_null() {
                return Ok(json!({"stamp":key,"detail":version}));
            }
            ensure!(v["stamp"] == key, "目标已更新，请重新预览");
            ensure!(
                db.db.execute(
                    "INSERT OR IGNORE INTO forge_posts(key,status) VALUES(?,'pending')",
                    [&key]
                )? == 1,
                "此请求已发送或结果待核实，未重复发送"
            );
            let response = api
                .call(&url, Some(data))
                .context("未取得发送回执，请到远端核实，已阻止重复发送")?;
            db.db
                .execute("UPDATE forge_posts SET status='done' WHERE key=?", [&key])?;
            Ok(
                json!({"url":response["web_url"].as_str().or(response["html_url"].as_str()),"id":response["iid"].as_u64().or(response["number"].as_u64()).or(response["id"].as_u64())}),
            )
        }
        _ => bail!("未知协作操作"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
    };
    #[test]
    fn providers_issue_review_ci_reply_and_uncertain_receipt() -> Result<()> {
        for gh in [true, false] {
            let server = TcpListener::bind("127.0.0.1:0")?;
            let host = server.local_addr()?.to_string();
            let writes = Arc::new(AtomicUsize::new(0));
            let observed = writes.clone();
            let worker = thread::spawn(move || -> Result<()> {
                for socket in server.incoming() {
                    let mut input = BufReader::new(socket?);
                    let mut line = String::new();
                    input.read_line(&mut line)?;
                    let uri = line.split_whitespace().nth(1).unwrap();
                    if uri == "/end" {
                        break;
                    }
                    let path = uri.split('?').next().unwrap();
                    let mut token = false;
                    let mut length = 0;
                    for header in input.by_ref().lines() {
                        let line = header?;
                        if line.is_empty() {
                            break;
                        }
                        if let Some(n) = line.strip_prefix("Content-Length: ") {
                            length = n.parse()?
                        }
                        token |= line
                            == if gh {
                                "Authorization: Bearer FAKE-ONLY"
                            } else {
                                "PRIVATE-TOKEN: FAKE-ONLY"
                            };
                    }
                    ensure!(token && !uri.contains("FAKE-ONLY"), "header mismatch");
                    let response = if line.starts_with("POST") {
                        let mut payload = vec![0; length];
                        input.read_exact(&mut payload)?;
                        let body: Value = serde_json::from_slice(&payload)?;
                        observed.fetch_add(1, Ordering::SeqCst);
                        if path.ends_with("/pulls") || path.ends_with("/merge_requests") {
                            if body["title"] == "title" {
                                continue;
                            }
                            assert_eq!(body["title"], "published");
                            assert_eq!(
                                body[if gh { "head" } else { "source_branch" }],
                                "confirmed"
                            );
                            json!({"iid":11,"number":11})
                        } else {
                            assert!(path.ends_with(if gh {
                                "/comments/8/replies"
                            } else {
                                "/discussions/thread/notes"
                            }));
                            assert_eq!(body["body"], "review \"ok\"\n第二行");
                            json!({"id":10})
                        }
                    } else if path.ends_with("/user") {
                        json!({"login":"qa","username":"qa"})
                    } else if path.ends_with("/issues") {
                        json!([{"number":1,"iid":1,"title":"issue"}])
                    } else if path.ends_with("/issues/1") {
                        json!({"title":"issue","body":"demo","description":"demo"})
                    } else if path.ends_with("/2") {
                        json!({"title":"pr","sha":"cafe","head":{"sha":"cafe"}})
                    } else if path.ends_with("/check-runs") {
                        json!({"check_runs":[{"name":"ci","conclusion":"failure"}]})
                    } else if path.ends_with("/pipelines") {
                        json!([{"id":3,"sha":"cafe"}])
                    } else if path.ends_with("/jobs") {
                        json!([{"name":"ci","status":"failed"}])
                    } else if path.ends_with("/comments") {
                        json!([{"id":9,"in_reply_to_id":8,"user":{"login":"other"},"body":"test"}])
                    } else if path.ends_with("/discussions") {
                        json!([{"id":"thread","notes":[{"id":9,"author":{"username":"other"},"body":"test"}]}])
                    } else if path.ends_with("/files") || path.ends_with("/diffs") {
                        json!([{"filename":"lib","new_path":"lib","patch":"+safe","diff":"+safe"}])
                    } else if path.contains("/branches/") {
                        json!({"commit":{"id":"cafe","sha":"cafe"}})
                    } else if path.ends_with("/pulls") || path.ends_with("/merge_requests") {
                        json!([])
                    } else {
                        assert!(path.ends_with(if gh {
                            "/repos/org/demo"
                        } else {
                            "/projects/org%2Fsub%2Fdemo"
                        }));
                        json!({"default_branch":"main"})
                    };
                    let body = response.to_string();
                    write!(
                        input.get_mut(),
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )?;
                }
                Ok(())
            });
            let dir = tempfile::tempdir()?;
            let root = dir.path().canonicalize()?;
            let db = Store::open(&root.join("storage"))?;
            let config = if gh {
                json!({"provider":"github","repo":"org/demo","host":host})
            } else {
                json!({"provider":"gitlab","repo":"org/sub/demo","host":host})
            };
            let call = |mut v: Value| {
                v["config"] = config.clone();
                v["config"]["account"] = json!("qa");
                handle(&db, &root, 0, &v)
            };
            let info = call(json!({"action":"connect","token":"FAKE-ONLY"}))?;
            assert_eq!(info["account"], "qa");
            assert!(!info.to_string().contains("FAKE-ONLY"));
            assert_eq!(
                call(json!({"action":"list","issue":true}))?["items"][0]["id"],
                1
            );
            assert_eq!(
                call(json!({"action":"detail","issue":true,"id":1}))?["body"],
                "demo"
            );
            assert_eq!(
                call(json!({"action":"session","issue":true,"id":1,"title":"issue"}))?["session"],
                1
            );
            let pr = call(json!({"action":"detail","id":2}))?;
            assert_eq!(pr["checks"][0]["name"], "ci");
            assert!(s(&pr["patch"]).contains("+safe"));
            let mut reply = json!({"action":"reply","id":2,"sha":"old","comment":9,"body":"review \"ok\"\n第二行"});
            assert!(call(reply.clone()).is_err());
            reply["sha"] = json!("cafe");
            reply["stamp"] = call(reply.clone())?["stamp"].clone();
            assert_eq!(call(reply.clone())?["id"], 10);
            assert!(call(reply).is_err());
            let mut create = json!({"action":"create","title":"title","body":"demo","head":"topic","base":"main"});
            create["stamp"] = call(create.clone())?["stamp"].clone();
            assert!(
                call(create.clone())
                    .unwrap_err()
                    .to_string()
                    .contains("回执")
            );
            assert!(call(create).unwrap_err().to_string().contains("重复"));
            let mut create = json!({"action":"create","title":"published","body":"demo","head":"confirmed","base":"main"});
            create["stamp"] = call(create.clone())?["stamp"].clone();
            assert_eq!(call(create.clone())?["id"], 11);
            assert!(call(create).is_err());
            assert_eq!(writes.load(Ordering::SeqCst), 3);
            call(json!({"action":"disconnect"}))?;
            assert!(call(json!({"action":"config"}))?.is_null());
            std::net::TcpStream::connect(host)?.write_all(b"GET /end HTTP/1.1\r\n\r\n")?;
            worker.join().unwrap()?;
        }
        Ok(())
    }
}
