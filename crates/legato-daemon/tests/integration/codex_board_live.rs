//! Opt-in end-to-end tests. Both agents use real Codex credentials and quota.
//! No prompt asks the working agent to draw or calls a drawing tool directly.
use super::{
    common::test_config,
    four_shapes::{init_git_repo, setup_workspace_and_thread},
};
use legato_client::DaemonClient;
use legato_protocol::{
    AgentSelection, DrawingOptions, DrawingState, IsolationMode, NativePermissionSelection,
    PushEvent, RunBoardWatchResult, RunShape, RunStartParams, RunStartResult, RunStatus,
    RunSteerResult,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tempfile::tempdir;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn drawing() -> DrawingOptions {
    DrawingOptions {
        model: std::env::var("LEGATO_DRAWING_MODEL").ok(),
        reasoning_effort: Some("low".into()),
        ..Default::default()
    }
}

async fn run_cases(cases: &[(&str, bool, &str)]) -> Result<Vec<Vec<Value>>> {
    let dir = tempdir()?;
    let repo = dir.path().join("repo");
    init_git_repo(&repo)?;
    // This isolated fixture gives the drawing agent time to respond while the
    // main job runs. It has no dependency on the board, its timing or its APIs.
    std::fs::write(
        repo.join("sample.py"),
        r#"import sys, time
if sys.argv[1] == "baseline":
    print("Baseline latency: 816 ms")
else:
    time.sleep(25)
    print("New latency: 102 ms")
"#,
    )?;
    std::fs::write(dir.path().join("run-board.json"), r#"{"cooldown_secs":2}"#)?;
    let mut cfg = test_config(dir.path(), None);
    cfg.allow_mock_fallback = false;
    cfg.live_cli_execution = true;
    let h = legato_daemon::start_server(cfg).await?;
    let c = DaemonClient::connect(&h.socket_path).await?;
    let (_, thread) = setup_workspace_and_thread(&c, &repo, "Codex board integration").await?;
    let db = &h.state.store;
    let mut session = None;
    let mut results = Vec::new();
    let mut history = Vec::new();

    for &(case, enabled, prompt) in cases {
        let start = Instant::now();
        let mut events = c.subscribe();
        let timed = matches!(case, "measure" | "correction");
        let started: RunStartResult = c
            .call(
                "run.start",
                &RunStartParams {
                    thread_id: thread.id.clone(),
                    prompt: prompt.into(),
                    title_input: Some(prompt.into()),
                    shape: RunShape::Single,
                    board_enabled: Some(enabled),
                    drawing: enabled.then(drawing),
                    agents: vec![AgentSelection {
                        agent_id: "codex".into(),
                        model: None,
                        reasoning_effort: Some("low".into()),
                        role_tag: None,
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    }],
                    // Keep command execution inside the disposable workspace.
                    isolation_mode: if timed {
                        IsolationMode::DirectSnapshot
                    } else {
                        IsolationMode::ReadOnly
                    },
                    native_permission: timed.then(|| NativePermissionSelection::Dimensions {
                        values: [
                            ("sandbox".into(), "workspace-write".into()),
                            ("approval_policy".into(), "never".into()),
                        ]
                        .into_iter()
                        .collect(),
                    }),
                    ..Default::default()
                },
            )
            .await?;
        let id = started.run.id;
        let watch = json!({"run_id":id,"enabled":true});
        let initial: RunBoardWatchResult = c.call("run.board.watch", &watch).await?;
        let view = initial.board.ok_or("missing initial snapshot")?;
        assert!(view.native_board);
        assert_eq!(view.board_enabled, enabled);
        assert!(view.scene.is_none(), "a new turn inherited a scene");
        let mut frames: Vec<Value> = Vec::new();
        let mut seen_times = Vec::new();
        let mut in_chat = false;
        let mut done = false;
        let mut steered = false;
        let mut active = enabled;
        while start.elapsed() < Duration::from_secs(180) {
            if let Ok(ev) = tokio::time::timeout(Duration::from_millis(300), events.recv()).await {
                match ev?.1 {
                    PushEvent::RunBoardChanged(b) if b.run_id == id && !in_chat => {
                        assert!(b.cards.is_empty() && b.pending.is_empty());
                        eprintln!(
                            "{case} {:?} rev={} {:?} {:?} {:?}",
                            start.elapsed(),
                            b.revision,
                            b.run_status,
                            b.drawing_state,
                            b.drawing_error
                        );
                        if let Some(scene) = b.scene
                            && frames.last() != Some(&scene)
                        {
                            seen_times.push(start.elapsed().as_millis());
                            frames.push(scene);
                            if timed && frames.len() == 1 {
                                assert_eq!(
                                    b.run_status,
                                    RunStatus::Running,
                                    "missing live progress"
                                );
                                assert_eq!(b.drawing_state, Some(DrawingState::Active));
                                if case == "measure" {
                                    // Same RPC as leaving the board tab. No other connection watches it.
                                    let _: RunBoardWatchResult = c
                                        .call(
                                            "run.board.watch",
                                            &json!({"run_id":id,"enabled":false}),
                                        )
                                        .await?;
                                    in_chat = true;
                                } else {
                                    let steer: RunSteerResult = c.call("run.steer",&json!({
                                        "run_id":id,
                                        "text":"更正：乙已启用独立数据库 blue.db，甲仍用 base.db。请按新情况回答，写出两个路径。"
                                    })).await?;
                                    steered = steer.delivered_live;
                                }
                            }
                        }
                        if b.drawing_state == Some(DrawingState::Finished) {
                            assert!(b.drawing_error.is_none(), "{case}: {:?}", b.drawing_error);
                            assert!(b.run_status.is_terminal());
                            done = true;
                            break;
                        }
                    }
                    PushEvent::RunUpdated(r) if r.id == id && r.status.is_terminal() => {
                        eprintln!(
                            "{case} {:?} main {:?} {:?}",
                            start.elapsed(),
                            r.status,
                            r.error_detail
                        );
                    }
                    _ => {}
                }
            }
            let status = db.get_run(&id)?.status;
            if case == "enable" && !active && status == RunStatus::Running {
                let result: RunBoardWatchResult = c
                    .call(
                        "run.board.enable",
                        &json!({"run_id":id,"drawing":drawing()}),
                    )
                    .await?;
                assert!(result.board.ok_or("missing enabled board")?.board_enabled);
                active = true;
            }
            if status.is_terminal() {
                if !active || status != RunStatus::Succeeded {
                    break;
                }
                // Finalization happens after the working run succeeds. While in chat,
                // wait for a persisted finished scene without re-subscribing.
                if in_chat && let Some(record) = db.load_board(&id)? {
                    let snapshot: Value = serde_json::from_str(&record.snapshot_json)?;
                    if snapshot["drawing_state"] == "finished" {
                        assert!(
                            snapshot["drawing_error"].is_null(),
                            "{:?}",
                            snapshot["drawing_error"]
                        );
                        if frames.last() != Some(&snapshot["scene"]) {
                            frames.push(snapshot["scene"].clone());
                            seen_times.push(start.elapsed().as_millis());
                        }
                        done = true;
                        break;
                    }
                }
            }
        }
        let run = db.get_run(&id)?;
        let node = db
            .list_run_nodes_for_run(&id)?
            .into_iter()
            .find(|n| n.node_key == "answer")
            .ok_or("no answer node")?;
        eprintln!(
            "{case} {:?} working_model={:?} tokens={}/{} frames={} text={}",
            start.elapsed(),
            node.model,
            node.tokens_in,
            node.tokens_out,
            frames.len(),
            node.output_md.chars().take(420).collect::<String>()
        );
        if let Some(out) = std::env::var_os("LEGATO_BOARD_CAPTURE") {
            std::fs::write(
                PathBuf::from(out).join(format!("{case}.json")),
                serde_json::to_vec_pretty(
                    &json!({"frames":frames,"answer":node.output_md,"model":node.model,"elapsed_ms":start.elapsed().as_millis(),"frame_ms":seen_times,"last_usage":[node.tokens_in,node.tokens_out]}),
                )?,
            )?;
        }
        assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error_detail);
        assert!(!node.output_md.is_empty());
        for name in ["legato_board_update", "get_tool_detail"] {
            assert!(
                !node.output_md.contains(name),
                "drawing leaked into main response"
            );
        }
        let sid = db
            .run_node_native_session(&node.id)?
            .ok_or("missing native Codex session")?;
        assert_eq!(&sid, session.get_or_insert(sid.clone()));
        if case == "measure" {
            assert!(in_chat);
        }
        if case == "correction" {
            assert!(steered);
        }
        if case == "enable" {
            assert!(active);
        }
        if active {
            assert!(done, "drawing agent did not finish");
            assert!(!frames.is_empty(), "{case}: missing scene");
        } else {
            assert!(frames.is_empty());
        }
        let again = DaemonClient::connect(&h.socket_path).await?;
        let restored: RunBoardWatchResult = again.call("run.board.watch", &watch).await?;
        let board = restored.board.ok_or("no restored board")?;
        assert_eq!(board.scene.as_ref(), frames.last());
        if active {
            assert_eq!(board.drawing_state, Some(DrawingState::Finished));
            assert!(board.drawing_error.is_none());
            history.push((id, board.scene.ok_or("missing final scene")?));
        }
        results.push(frames);
    }
    // A later answer must not mutate any earlier scene in the same thread.
    for (id, scene) in history {
        let record = db.load_board(&id)?.ok_or("no persisted scene")?;
        let snapshot: Value = serde_json::from_str(&record.snapshot_json)?;
        assert_eq!(snapshot["scene"], scene);
        assert_eq!(snapshot["drawing_state"], "finished");
    }
    h.shutdown().await;
    Ok(results)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "two real Codex agents, consumes quota"]
async fn dual_agent_live_progress_chat_switch_and_two_turns() -> Result {
    let frames = run_cases(&[
        ("measure", true, "比较两个版本的响应时间。先单独运行 python3 sample.py baseline，并向我简短报告基线数值和下一步。随后单独运行 python3 sample.py current（模拟采样需等 25 秒），等它正常退出再比较两次结果，告诉我两次毫秒数和提速倍数。请实际执行，不要读脚本推测，不修改文件。"),
        ("follow", true, "换个问题。假设周三销量 237 件，周四销量 316 件，用原始件数作对比并计算增加了多少件。")
    ]).await?;
    assert!(frames[0].len() >= 2, "no new scene after returning to chat");
    let final_measure = frames[0].last().ok_or("no final comparison")?.to_string();
    assert!(
        final_measure.contains("102") && final_measure.contains("816"),
        "{final_measure}"
    );
    let follow = frames[1].last().ok_or("no second scene")?.to_string();
    assert!(follow.contains("316") && follow.contains("237"), "{follow}");
    assert!(!follow.contains("816 ms"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "starts a drawing agent mid-run, uses real Codex quota"]
async fn dual_agent_enable_during_run() -> Result {
    run_cases(&[(
        "enable",
        false,
        "比较两个版本的响应时间，第一版 300 毫秒，第二版 75 毫秒，分别解释绝对变化与相对变化。",
    )])
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "steers a real Codex task mid-turn, uses quota"]
async fn live_correction_updates_the_same_run() -> Result {
    let updates = run_cases(&[("correction",true,"甲、乙两实例都写 base.db。请先简要说明数据冲突风险，再运行一次 python3 sample.py current（需 25 秒），等它结束后结合采样耗时、写入路径，给出核查步骤，不修改文件。")]).await?;
    let frames = &updates[0];
    assert!(frames.len() >= 2);
    assert!(!frames[0].to_string().contains("blue.db"));
    assert!(
        frames
            .last()
            .ok_or("no correction")?
            .to_string()
            .contains("blue.db")
    );
    Ok(())
}

async fn autonomous(case: &str, prompt: &str) -> Result {
    let frames = run_cases(&[(case, true, prompt)]).await?;
    assert!(!frames[0].is_empty(), "no scene for {case}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "uses real Codex quota"]
async fn autonomous_isolation() -> Result {
    autonomous("isolation", "桌面端同时开甲乙两个实例，默认都写 data/tasks.db。设置 PROFILE=B 后只有乙改写 profiles/B/tasks.db。请解释切换前后有哪些写入冲突，给出可验证的建议。").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "uses real Codex quota"]
async fn autonomous_performance() -> Result {
    autonomous("performance", "测试环境同一操作的最长卡顿从 340 ms 变成 17 ms，目标提速 30 倍。请解释优化效果、是否达标，还差多少。").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "uses real Codex quota"]
async fn autonomous_bezier() -> Result {
    autonomous("bezier", "一条二次贝塞尔曲线端点固定在 (0,0)、(8,0)。控制点从 (4,6) 移到 (6,-4)，两条曲线的形状和 t=0.5 的位置怎么变？请直观对照解释。").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "uses real Codex quota"]
async fn autonomous_weather() -> Result {
    autonomous("weather", "一份模拟天气观测给出气温 3°C、体感 −2°C、阵风 44 km/h，次日阵风 58 km/h，降雨概率 15%。请解释为什么觉得冷，比较两天骑车的风险。").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "uses real Codex quota"]
async fn autonomous_parallel() -> Result {
    autonomous("parallel", "测试流水线先构建 8 秒，再并行运行单元测试 11 秒、集成测试 26 秒和静态检查 5 秒，全通过才部署 4 秒。这次集成测试失败，另两项通过。请分析关键路径、实际耗时和部署状态。").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "uses real Codex quota"]
async fn autonomous_search() -> Result {
    autonomous("search", "在升序数组 [3, 6, 9, 14, 22, 27, 34, 40, 45] 中二分查找 27。用闭区间，从 0 编号，中点下取整。请解释每轮舍弃的范围和最后的下标。").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "uses real Codex quota"]
async fn ordinary_codex_chat_never_draws() -> Result {
    let frames = run_cases(&[("greeting", false, "你好，和我打个招呼就行。")]).await?;
    assert!(frames[0].is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "uses real Codex quota"]
async fn autonomous_mac_storage() -> Result {
    autonomous("storage", "仅根据这份 Mac 只读扫描样例分析，无需访问电脑或运行命令。磁盘 994.7 GB，可用 19.13 GB，已扫描 5688972 个文件、统计占用 895.47 GB，其中开发工具缓存 50.4 GB，独立的安装包 25.9 GB，虚拟机 148 GB 尚未确认是否有备份。先展示空间和扫描指标，再比较候选项及风险。没有执行清理。").await
}
