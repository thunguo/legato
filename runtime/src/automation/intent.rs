//! The selected harness proposes data. This path cannot save, schedule, or execute the proposal.
use super::*;

fn concrete(v: &Value) -> bool {
    s(v) != "auto" && crate::hub::valid(s(v))
}

pub(super) fn prompt(db: &Connection, v: &Value, bound: bool) -> Result<String> {
    ensure!(concrete(&v["harness"]), "请先选定一个负责拟定的执行者");
    let team = arr(&v["team"]);
    ensure!(
        team.len() <= 4 && team.iter().all(concrete),
        "请核对参与的执行者"
    );
    Ok(format!(
        r#"LEGATO_INTENT_V1
你是用户选中的拟定者。只输出一个 JSON 对象，不读文件、不调用工具、不执行任务、不授予权限。只根据末尾用户原话选择一种类型。含糊、无法表达或涉及多个独立设置时返回 {{"question":"需用户澄清的具体问题"}}。不要擅自补全时间、范围或授权。
自动化 {{"kind":"automation","name":"短名称","trigger":"daily|weekly|interval|git|files|manual","time":"HH:MM","day":5,"minutes":60,"watch":"","prompt":"每次的具体任务，包括用户决定条件","harness":"执行者ID","team":["claude","codex"],"mode":"compare|talk"}}。本机时间，周日0，周五5。单人 team 为空，分别检查用 compare，多阶段可用 graph 替代 team。
项目指令 {{"kind":"instruction","body":"长期规则原文"}}；记忆 {{"kind":"memory","scope":"user|workspace|project|session","body":"记忆内容"}}。勿自行扩大范围。
项目修改后持续审查 {{"kind":"review","reviewer":"审查者ID","developer":"可省略的修复者ID","enabled":true}}。单次审查使用工作流。
工作流 {{"kind":"workflow","graph":{{...}}}}。仅 graph 内部使用以下规范：
{}
以上规范只定义 graph。外层必须返回 kind 或 question。可用入口 {}，已绑定项目 {}，主执行者 {}，当前多选 {}，协作模式 {}。保留点名的执行者、顺序和重复实例，不替换。用户原话 {}"#,
        workflow::graph::SCHEMA,
        crate::hub::planner_targets(db)?,
        bound,
        v["harness"],
        json!(team),
        v["mode"],
        v["text"]
    ))
}

fn graph(mut g: Value, bound: bool) -> Result<Value> {
    workflow::graph::validate(&g, bound)?;
    for node in g["nodes"].as_array_mut().context("缺少节点")? {
        // Project bindings and profiles must be selected locally.
        for key in [
            "project",
            "references",
            "profile",
            "input",
            "outputs",
            "x",
            "y",
        ] {
            node.as_object_mut().context("节点格式错误")?.remove(key);
        }
        if let Some(team) = node["team"].as_array_mut() {
            for m in team {
                *m = json!({"harness":m["harness"],"access":if m["access"]=="ask"{"ask"}else{"read"}});
            }
        }
    }
    workflow::graph::validate(&g, bound)?;
    Ok(g)
}

pub(super) fn preview(home: &Path, path: &str, raw: &Value) -> Result<Value> {
    if let Some(q) = raw["question"].as_str() {
        bail!("请补充说明：{q}")
    }
    let bound = !path.is_empty();
    let kind = s(&raw["kind"]);
    let mut d = json!({"kind":kind});
    match kind {
        "instruction" | "memory" => {
            let scope = if kind == "instruction" {
                "instruction"
            } else {
                s(&raw["scope"])
            };
            ensure!(
                matches!(scope, "user" | "workspace" | "session")
                    || (bound && matches!(scope, "project" | "instruction")),
                "请先选择项目或明确记忆范围"
            );
            let body = s(&raw["body"]).trim();
            ensure!(!body.is_empty() && body.len() <= 32768, "请检查内容长度");
            d["scope"] = json!(scope);
            d["body"] = json!(body);
        }
        "review" => {
            ensure!(bound, "请先选择要持续审查的项目");
            ensure!(
                concrete(&raw["reviewer"]) && raw["enabled"].is_boolean(),
                "请明确审查者和启停状态"
            );
            if !s(&raw["developer"]).is_empty() {
                ensure!(
                    concrete(&raw["developer"]) && raw["developer"] != "pi",
                    "请核对修复者"
                );
                d["developer"] = raw["developer"].clone();
            }
            d["reviewer"] = raw["reviewer"].clone();
            d["enabled"] = raw["enabled"].clone();
        }
        "workflow" => match graph(raw["graph"].clone(), bound) {
            Ok(g) => d["graph"] = g,
            Err(err) => {
                let nodes = arr(&raw["graph"]["nodes"]);
                ensure!(
                    (1..=24).contains(&nodes.len()) && nodes.iter().all(Value::is_object),
                    "{err}"
                );
                d["graph"] = raw["graph"].clone();
                d["error"] = json!(err.to_string());
            }
        },
        "automation" => {
            let mut a = json!({"access":"read","cwd":path,"carry":false});
            for key in ["name", "prompt", "trigger", "team", "harness", "mode"] {
                if !raw[key].is_null() {
                    a[key] = raw[key].clone()
                }
            }
            match s(&raw["trigger"]) {
                "weekly" | "daily" => {
                    a["time"] = raw["time"].clone();
                    if raw["trigger"] == "weekly" {
                        a["day"] = raw["day"].clone()
                    }
                }
                "interval" => a["minutes"] = raw["minutes"].clone(),
                "files" => a["watch"] = raw["watch"].clone(),
                _ => (),
            }
            ensure!(
                concrete(&a["harness"]) && arr(&a["team"]).iter().all(concrete),
                "请核对自动化执行者"
            );
            ensure!(
                a["mode"].is_null() || matches!(s(&a["mode"]), "compare" | "talk"),
                "请核对协作方式"
            );
            if !raw["graph"].is_null() {
                ensure!(arr(&a["team"]).is_empty(), "请选择工作流或并行任务");
                a["graph"] = graph(raw["graph"].clone(), bound)?;
            }
            d["spec"] = normalize(home, a)?;
        }
        _ => bail!("无法判断要创建的内容，请说明是工作流、自动化、项目指令、持续审查还是记忆"),
    }
    Ok(json!({"state":"done","draft":d}))
}

#[test]
fn previews_are_scoped_data_only() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("private");
    let project = tmp.path().join("project");
    std::fs::create_dir(&project)?;
    let path = project.to_str().unwrap();
    let mut a = json!({"kind":"automation","name":"每周检查","prompt":"检查后待用户决定","harness":"claude","team":["claude","codex"],"mode":"compare","trigger":"weekly","day":5,"time":"15:00","cwd":"/","enabled":true,"access":"scope","commands":["npm test"],"carry":true});
    let p = preview(&home, path, &a)?;
    let d = &p["draft"]["spec"];
    assert_eq!(d["team"], a["team"]);
    assert_eq!(d["time"], "15:00");
    assert_eq!(d["day"], 5);
    assert_eq!(d["access"], "read");
    assert_eq!(d["carry"], false);
    assert_eq!(d["commands"], json!([]));
    assert!(d["enabled"].is_null());
    a["time"] = Value::Null;
    assert!(preview(&home, path, &a).is_err());
    let rule = json!({"kind":"instruction","body":"必须兼容旧版","scope":"user"});
    assert!(preview(&home, "", &rule).is_err());
    assert_eq!(
        preview(&home, path, &rule)?["draft"]["scope"],
        "instruction"
    );
    let r = preview(
        &home,
        path,
        &json!({"kind":"review","enabled":true,"reviewer":"codex","autoFix":true,"approveCheck":true}),
    )?;
    assert!(r["draft"]["autoFix"].is_null() && r["draft"]["approveCheck"].is_null());
    assert!(
        preview(
            &home,
            path,
            &json!({"kind":"workflow","graph":{"nodes":[]}})
        )
        .is_err()
    );
    assert!(
        preview(
            &home,
            path,
            &json!({"kind":"memory","scope":"global","body":"abc"})
        )
        .is_err()
    );
    let write = json!({"kind":"workflow","graph":{"title":"notes","nodes":[{"id":"a","title":"写","kind":"write","harness":"codex","prompt":"write the answers","deps":[]}]}});
    let drafted = preview(&home, "", &write)?;
    assert!(drafted["draft"]["error"].is_null());
    assert_eq!(drafted["draft"]["graph"]["nodes"][0]["kind"], "write");
    let check = json!({"kind":"workflow","graph":{"title":"notes","nodes":[{"id":"c","title":"测","kind":"check","harness":"codex","prompt":"run the suite","deps":[],"command":"npm test"}]}});
    let rejected = preview(&home, "", &check)?;
    assert!(rejected["draft"]["error"].as_str().unwrap_or("").contains("需绑定项目"));
    assert_eq!(rejected["draft"]["graph"]["nodes"][0]["id"], "c");
    Ok(())
}
