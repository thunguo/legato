use legato_protocol::{ErrorCode, RpcError, WorkflowDef, WorkflowJoinPolicy, WorkflowSuggestedFix};

fn workflow(nodes: &str) -> Result<WorkflowDef, RpcError> {
    WorkflowDef::from_yaml(&format!("name: validation\nnodes:\n{nodes}"))
}

#[test]
fn routes_are_ordered_even_when_declared_in_reverse() -> Result<(), RpcError> {
    let def = workflow(
        r#"
- {id: ship, kind: command, command: deploy, read_only: true}
- {id: choose, kind: command, command: check, deps: [start], routes: [{target_node_id: ship}]}
- {id: start, kind: command, command: prepare, routes: [{target_node_id: choose}]}
"#,
    )?;
    let validation = def.validate();
    assert_eq!(validation.topological_order, ["start", "choose", "ship"]);
    assert!(validation.issues.iter().any(|issue| {
        matches!(&issue.suggested_fix, Some(WorkflowSuggestedFix::InsertGateBefore { node_id }) if node_id == "ship")
            && issue.detail.contains("start -> choose -> ship")
    }));
    Ok(())
}

#[test]
fn routes_do_not_bypass_dependencies_or_supply_approval() -> Result<(), RpcError> {
    let mut def = workflow(
        r#"
- {id: ship, kind: command, command: deploy, deps: [gate]}
- {id: entry, kind: command, command: deploy}
- {id: gate, kind: gate, routes: [{target_node_id: entry}]}
- {id: choose, kind: command, command: check, routes: [{target_node_id: ship}]}
"#,
    )?;
    for policy in [
        WorkflowJoinPolicy::AllSuccess,
        WorkflowJoinPolicy::AnySuccess,
        WorkflowJoinPolicy::NoneFailedMinOneSuccess,
    ] {
        def.nodes[0].join_policy = policy;
        let validation = def.validate();
        assert!(validation.valid);
        let paths = def.find_gate_free_reachability(&validation.topological_order);
        assert_eq!(paths["entry"], ["entry"]);
        assert!(!paths.contains_key("ship"));
    }
    Ok(())
}

#[test]
fn none_failed_requires_a_skippable_gate_and_one_success() -> Result<(), RpcError> {
    let mut def = workflow(
        r#"
- {id: ship, kind: command, command: deploy, deps: [gate, check], join_policy: none_failed_min_one_success}
- {id: gate, kind: gate, deps: [choose]}
- {id: check, kind: command, command: test, deps: [choose]}
- id: choose
  kind: command
  command: decide
  routes: [{route_key: review, target_node_id: gate}, {route_key: fast, target_node_id: check}]
"#,
    )?;
    let bypasses = |def: &WorkflowDef| {
        let validation = def.validate();
        assert!(validation.valid);
        def.find_gate_free_reachability(&validation.topological_order)
            .contains_key("ship")
    };
    assert!(bypasses(&def));
    def.nodes[0].join_policy = WorkflowJoinPolicy::AllSuccess;
    assert!(!bypasses(&def));
    def.nodes[3].routes.pop(); // No alternative match, so the scheduler keeps the gate.
    def.nodes[0].join_policy = WorkflowJoinPolicy::NoneFailedMinOneSuccess;
    assert!(!bypasses(&def));
    def.nodes[0].join_policy = WorkflowJoinPolicy::AnySuccess;
    assert!(bypasses(&def));
    Ok(())
}

#[test]
fn mixed_dependency_route_cycle_is_rejected() -> Result<(), RpcError> {
    let def = workflow(
        r#"
- {id: a, kind: command, command: a, deps: [b], routes: [{target_node_id: c}]}
- {id: b, kind: command, command: b, deps: [c]}
- {id: c, kind: command, command: c}
"#,
    )?;
    let validation = def.validate();
    assert!(!validation.valid);
    assert!(validation.topological_order.is_empty());
    assert!(
        validation
            .issues
            .iter()
            .any(|i| i.code == ErrorCode::WorkflowCycleDetected)
    );
    Ok(())
}

#[test]
fn independent_retries_are_valid_but_a_three_way_retrigger_cycle_is_not() -> Result<(), RpcError> {
    let mut def = workflow(
        r#"
- {id: check_a, kind: command, command: test, deps: [a], on_fail: {target_node_key: a}}
- {id: check_b, kind: command, command: test, deps: [b], on_fail: {target_node_key: b}}
- {id: check_c, kind: command, command: test, deps: [c], on_fail: {target_node_key: c}}
- {id: a, kind: command, command: build}
- {id: b, kind: command, command: build}
- {id: c, kind: command, command: build}
"#,
    )?;
    assert!(def.validate().valid);
    def.nodes[0].deps.push("c".into());
    def.nodes[1].deps.push("a".into());
    assert!(def.validate().valid);
    def.nodes[2].deps.push("b".into());
    let validation = def.validate();
    assert!(!validation.valid);
    assert!(validation.issues.iter().any(|issue| {
        issue.code == ErrorCode::WorkflowCycleDetected
            && issue
                .detail
                .contains("check_a -> check_b -> check_c -> check_a")
    }));
    Ok(())
}
