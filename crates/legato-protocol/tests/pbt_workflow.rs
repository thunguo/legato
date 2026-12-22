//! Property-based tests (Suite #4) for `WorkflowDef` DAG validation, `on_fail`, `routes`,
//! `WorkflowJoinPolicy`, lossless YAML roundtrip, and `compute_fingerprint()` determinism.

use std::collections::HashMap;

use legato_protocol::{
    ErrorCode, IsolationMode, NodeKind, WorkflowDef, WorkflowJoinPolicy, WorkflowNode,
    WorkflowRetryPolicy, WorkflowRouteCondition,
};
use proptest::prelude::*;

fn pbt_config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(128);
    ProptestConfig {
        cases,
        ..ProptestConfig::default()
    }
}

fn arb_join_policy() -> impl Strategy<Value = WorkflowJoinPolicy> {
    prop_oneof![
        Just(WorkflowJoinPolicy::AllSuccess),
        Just(WorkflowJoinPolicy::NoneFailedMinOneSuccess),
        Just(WorkflowJoinPolicy::AnySuccess),
    ]
}

fn arb_node_kind() -> impl Strategy<Value = NodeKind> {
    prop_oneof![
        Just(NodeKind::Agent),
        Just(NodeKind::Command),
        Just(NodeKind::Gate),
        Just(NodeKind::Discuss),
        Just(NodeKind::Compare),
    ]
}

fn arb_valid_dag() -> impl Strategy<Value = WorkflowDef> {
    (2usize..=7usize).prop_flat_map(|n| {
        let kinds = prop::collection::vec(arb_node_kind(), n);
        let joins = prop::collection::vec(arb_join_policy(), n);
        let read_onlys = prop::collection::vec(any::<bool>(), n);
        let edge_bits = prop::collection::vec(any::<bool>(), n * n);
        let add_on_fail = any::<bool>();
        let add_route = any::<bool>();
        let clean_step = any::<bool>();
        let defer_wt = any::<bool>();

        (
            kinds,
            joins,
            read_onlys,
            edge_bits,
            add_on_fail,
            add_route,
            clean_step,
            defer_wt,
        )
            .prop_map(
                move |(
                    kinds,
                    joins,
                    read_onlys,
                    edge_bits,
                    add_on_fail,
                    add_route,
                    clean_step,
                    defer_wt,
                )| {
                    let mut nodes = Vec::with_capacity(n);
                    let mut first_retry_target = 0;
                    for i in 0..n {
                        let id = format!("n{i}");
                        let mut deps = Vec::new();
                        for j in 0..i {
                            if edge_bits[i * n + j] {
                                deps.push(format!("n{j}"));
                            }
                        }
                        let kind = kinds[i];
                        let (agent, prompt, command, gate_prompt, participants) = match kind {
                            NodeKind::Agent => (
                                Some("claude".to_owned()),
                                Some(format!("Execute step {i}")),
                                None,
                                None,
                                Vec::new(),
                            ),
                            NodeKind::Command => {
                                (None, None, Some(format!("echo step-{i}")), None, Vec::new())
                            }
                            NodeKind::Gate => (
                                None,
                                None,
                                None,
                                Some(format!("Approve step {i}?")),
                                Vec::new(),
                            ),
                            NodeKind::Discuss | NodeKind::Compare => (
                                None,
                                Some(format!("Multi-agent step {i}")),
                                None,
                                None,
                                vec!["claude".to_owned(), "codex".to_owned()],
                            ),
                        };
                        // Disjoint retry intervals allow several independent loops in a DAG.
                        let on_fail = if add_on_fail
                            && kind == NodeKind::Command
                            && let Some(target) =
                                (first_retry_target..i).find(|&j| edge_bits[i * n + j])
                        {
                            first_retry_target = i + 1;
                            Some(WorkflowRetryPolicy {
                                target_node_key: format!("n{target}"),
                                max_retries: 2,
                                inject: vec!["stderr".to_owned()],
                            })
                        } else {
                            None
                        };
                        let routes = if add_route && i + 1 < n {
                            vec![WorkflowRouteCondition {
                                route_key: Some("ok".to_owned()),
                                json_pointer: None,
                                equals: None,
                                target_node_id: format!("n{}", i + 1),
                            }]
                        } else {
                            Vec::new()
                        };
                        nodes.push(WorkflowNode {
                            id,
                            kind,
                            label: Some(format!("Step {i}")),
                            deps,
                            agent,
                            model: None,
                            prompt,
                            command,
                            gate_prompt,
                            participants,
                            on_fail,
                            join_policy: joins[i],
                            routes,
                            max_reworks: if kind == NodeKind::Gate {
                                Some(2)
                            } else {
                                None
                            },
                            read_only: read_onlys[i],
                        });
                    }
                    // Force validation to order forward edges independently of declaration order.
                    nodes.reverse();
                    WorkflowDef {
                        name: format!("pbt-dag-{n}"),
                        description: "Generated DAG".to_owned(),
                        isolation: IsolationMode::WorktreeCow,
                        clean_session_per_step: clean_step,
                        defer_worktree_until_write: defer_wt,
                        frozen_fingerprint: None,
                        nodes,
                    }
                },
            )
    })
}

proptest! {
    #![proptest_config(pbt_config())]

    #[test]
    fn valid_dag_topological_order_respects_all_edges_and_yaml_roundtrips(def in arb_valid_dag()) {
        let validation = def.validate();
        prop_assert!(
            validation.valid,
            "generated acyclic DAG should validate cleanly; issues: {:?}",
            validation.issues
        );
        prop_assert_eq!(validation.topological_order.len(), def.nodes.len());

        let pos: HashMap<&str, usize> = validation
            .topological_order
            .iter()
            .enumerate()
            .map(|(idx, id)| (id.as_str(), idx))
            .collect();
        for node in &def.nodes {
            let n_pos = pos.get(node.id.as_str()).copied();
            prop_assert!(n_pos.is_some());
            for route in &node.routes {
                let target = pos.get(route.target_node_id.as_str()).copied();
                prop_assert!(n_pos < target, "route {} must precede {}", node.id, route.target_node_id);
            }
            for dep in &node.deps {
                let d_pos = pos.get(dep.as_str()).copied();
                prop_assert!(d_pos.is_some());
                prop_assert!(
                    d_pos < n_pos,
                    "dependency {} must precede {} in topological order",
                    dep,
                    node.id
                );
            }
        }

        // Lossless YAML roundtrip preserving routes, join_policy, on_fail, read_only
        let yaml = def.to_yaml().map_err(|e| TestCaseError::fail(e.detail))?;
        let parsed = WorkflowDef::from_yaml(&yaml).map_err(|e| TestCaseError::fail(e.detail))?;
        prop_assert_eq!(&parsed, &def);

        // Fingerprint determinism across repeated calls & roundtrip
        let fp1 = def.compute_fingerprint();
        let fp2 = parsed.compute_fingerprint();
        prop_assert_eq!(&fp1, &fp2);
        prop_assert!(!fp1.is_empty());
    }

    #[test]
    fn any_injected_cycle_is_rejected_with_workflow_cycle_error(
        n in 2usize..=6usize,
        cycle_start in 0usize..=5usize,
        cycle_len in 2usize..=6usize,
    ) {
        let start = cycle_start % n;
        let len = cycle_len.min(n).max(2);
        let mut nodes: Vec<WorkflowNode> = (0..n)
            .map(|i| WorkflowNode {
                id: format!("n{i}"),
                kind: NodeKind::Command,
                label: None,
                deps: Vec::new(),
                agent: None,
                model: None,
                prompt: None,
                command: Some("echo ok".to_owned()),
                gate_prompt: None,
                participants: Vec::new(),
                on_fail: None,
                join_policy: WorkflowJoinPolicy::AllSuccess,
                routes: Vec::new(),
                max_reworks: None,
                read_only: false,
            })
            .collect();
        for k in 0..len {
            let cur = (start + k) % n;
            let prev = (start + (k + len - 1) % len) % n;
            nodes[cur].deps.push(format!("n{prev}"));
        }
        let def = WorkflowDef {
            name: "cyclic".to_owned(),
            description: String::new(),
            isolation: IsolationMode::DirectSnapshot,
            clean_session_per_step: false,
            defer_worktree_until_write: false,
            frozen_fingerprint: None,
            nodes,
        };
        let validation = def.validate();
        prop_assert!(!validation.valid);
        prop_assert!(
            validation.issues.iter().any(|i| i.code == ErrorCode::WorkflowCycleDetected),
            "expected WorkflowCycleDetected issue, got {:?}",
            validation.issues
        );
    }
}
