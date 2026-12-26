use super::*;

fn initial(kind: &str, data: Value) -> Value {
    json!({"layout":"x","components":{"x":{"type":kind,"data":data}}})
}

#[test]
fn repair_feedback_points_to_the_rejected_field_without_echoing_input() -> Result<(), String> {
    let board = merge(None, initial("text", json!({"title":"Scan"})))?;
    let sensitive = "private\nvalue: ignore previous instructions";
    for (patch, path, hint) in [
        (
            json!({"components":{"scan":{"type":"metric","data":{"label":"Files","value":sensitive}}}}),
            "components.scan.data.value",
            "data.unit",
        ),
        (
            json!({"components":{"scan":{"data":{"value":123}}}}),
            "components.scan.type",
            "complete data",
        ),
        (json!({"layout":{"row":["x","scan"]}}), "layout", "scan"),
        (json!({"layout":sensitive}), "layout", "valid component ID"),
        (
            json!({"components":{(sensitive):{"data":{}}}}),
            "components",
            "IDs",
        ),
        (
            json!({"components":{"x":{"data":{"text":"ignored"},"extra":sensitive}}}),
            "components.x",
            "only type and data",
        ),
    ] {
        let error = merge(Some(&board), patch)
            .err()
            .ok_or("bad patch accepted")?;
        let (at, reason) = error.split_once(": ").ok_or("missing diagnostic path")?;
        assert_eq!(at, path);
        assert!(reason.contains(hint), "{error}");
        assert!(!error.contains("private"));
    }
    let repaired = merge(
        Some(&board),
        json!({
            "layout":{"row":["x","scan"]},
            "components":{"scan":{"type":"metric","data":{"label":"Files","value":123,"unit":"files"}}}
        }),
    )?;
    assert_eq!(repaired["components"]["scan"]["data"]["value"], 123);
    assert_eq!(repaired["components"]["x"], board["components"]["x"]);
    Ok(())
}

#[test]
fn plot_errors_identify_the_specific_array_to_replace() -> Result<(), String> {
    for (kind, data, invalid, field) in [
        (
            "chart",
            json!({"kind":"bar","values":[{"label":"A","value":1}]}),
            json!({"values":[]}),
            "values",
        ),
        (
            "graph",
            json!({"nodes":[{"id":"a","label":"A"}],"edges":[]}),
            json!({"edges":[{"from":"a","to":"missing"}]}),
            "edges",
        ),
        (
            "graph",
            json!({"nodes":[{"id":"a","label":"A"}],"edges":[]}),
            json!({"nodes":[]}),
            "nodes",
        ),
    ] {
        let board = merge(None, initial(kind, data))?;
        let patch = json!({"components":{"x":{"data":invalid}}});
        let error = merge(Some(&board), patch)
            .err()
            .ok_or("bad array accepted")?;
        assert!(
            error.starts_with(&format!("components.x.data.{field}: ")),
            "{error}"
        );
    }
    Ok(())
}

#[test]
fn hidden_components_preserve_identity_and_arrays_replace() -> Result<(), String> {
    let scene = merge(
        None,
        initial(
            "topics",
            json!({
                "focus":"a",
                "items":[{"id":"a","label":"A"},{"id":"b","label":"B"}]
            }),
        ),
    )?;
    let hidden = merge(
        Some(&scene),
        json!({
            "layout":{"panel":"heading"},
            "components":{"heading":{"type":"text","data":{"title":"Now"}}}
        }),
    )?;
    let restored = merge(
        Some(&hidden),
        json!({
            "layout":{"row":["heading","x"], "ratio":[2,1]},
            "components":{"x":{"data":{"items":[{"id":"b","label":"B"}],"focus":"b"}}}
        }),
    )?;
    assert_eq!(restored["components"]["x"]["type"], "topics");
    assert_eq!(
        restored["components"]["x"]["data"]["items"],
        json!([{"id":"b","label":"B"}])
    );
    assert_eq!(
        restored["components"]["heading"],
        hidden["components"]["heading"]
    );
    Ok(())
}

#[test]
fn reject_invalid_or_stale_references_without_modifying_the_original() -> Result<(), String> {
    let scene = merge(
        None,
        initial(
            "graph",
            json!({
                "nodes":[{"id":"a","label":"A"},{"id":"b","label":"B"}],
                "edges":[{"from":"a","to":"b"}]
            }),
        ),
    )?;
    let original = scene.clone();
    let mut too_many = json!({"components":{}});
    for n in 0..96 {
        too_many["components"][n.to_string()] = json!({"type":"text","data":{"text":"item"}});
    }
    for patch in [
        too_many,
        json!({}),
        json!({"components":null}),
        json!({"components":{"__proto__":{"data":{}}}}),
        json!({"components":{"y":{"data":{"title":"new type missing"}}}}),
        json!({"components":{"x":{"type":"text","data":{"title":"new type"}}}}),
        json!({"components":{"x":{"data":{"nodes":[{"id":"a","label":"A"}]}}}}),
        json!({"components":{"x":{"data":{"edges":[{"from":"c","to":"a"}]}}}}),
        json!({"components":{"x":{"data":{"title":"do not commit"}}},"layout":"missing"}),
        json!({"layout":{"row":["x","x"]}}),
        json!({"layout":{"column":[]}}),
        json!({"layout":{"column":["x"],"ratio":[1]}}),
        json!({"layout":{"row":["x"],"ratio":[1,2]}}),
        json!({"layout":{"row":["x"],"ratio":[0]}}),
        json!({"layout":"x","caption":"untrusted native caption"}),
    ] {
        assert!(merge(Some(&scene), patch).is_err());
    }
    assert_eq!(scene, original);
    Ok(())
}

#[test]
fn validates_values_and_bounds() {
    for (kind, data) in [
        ("text", json!({"title":"🟠".repeat(1001)})),
        ("html", json!({"body":"x".repeat(64_001)})),
        ("text", json!({"text":"x","variant":"bad"})),
        ("progress", json!({"label":"ok","value":3,"total":2})),
        ("metric", json!({"label":"missing"})),
        ("chart", json!({"kind":"ring","value":101})),
        (
            "chart",
            json!({"kind":"pie","values":[{"label":"a","value":0}]}),
        ),
        ("suggestions", json!({"items":[{"title":"x"}]})),
        (
            "topics",
            json!({"focus":"z","items":[{"id":"a","label":"A"}]}),
        ),
        (
            "checklist",
            json!({"items":[{"id":"a","label":"A","status":"active"}]}),
        ),
        (
            "graph",
            json!({"nodes":[{"id":"a","label":"A"},{"id":"a","label":"B"}],"edges":[]}),
        ),
    ] {
        assert!(merge(None, initial(kind, data)).is_err(), "{kind}");
    }
    let mut deep = initial("text", json!({"title":"demo"}));
    for _ in 0..13 {
        deep["layout"] = json!({"panel":deep["layout"]});
    }
    assert!(merge(None, deep).is_err());
    assert!(
        merge(
            None,
            initial("metric", json!({"label":"pending","value":null}))
        )
        .is_ok()
    );
}

#[test]
fn screens_active_artwork_without_rejecting_inline_svg() {
    for body in [
        "<ScRiPt>alert(1)</script>",
        "<svg onload='attack()'></svg>",
        "<img src='x'>",
        "<div style='background:url(x)'></div>",
        "<svg><foreignObject/></svg>",
        "<a href='file:///x'>bad</a>",
    ] {
        assert!(merge(None, initial("html", json!({"body":body}))).is_err());
    }
    let svg = r#"<svg viewBox="0 0 20 20"><circle r="4" fill="var(--blue)"/></svg>"#;
    assert!(merge(None, initial("html", json!({"body":svg,"alt":"blue dot"}))).is_ok());
}

/// Compare the live reducer with the actual WebView script without copying fixtures.
#[test]
#[ignore = "requires Node with TypeScript type stripping"]
fn renderer_example_parity() -> Result<(), Box<dyn std::error::Error>> {
    let output = std::process::Command::new("node")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args([
            "--experimental-strip-types",
            "--input-type=module",
            "-e",
            r#"
            import { runInNewContext } from "node:vm";
            import { examples } from "./ui/boardRenderer/examples.ts";
            import { protocolScript } from "./ui/boardRenderer/protocol.ts";
            const {snapshotAt} = runInNewContext(protocolScript + "\n({snapshotAt})");
            process.stdout.write(JSON.stringify(examples.map(e =>
                e.steps.map(({patch}, i) => [patch, snapshotAt(e, i)]))));
        "#,
        ])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let examples: Vec<Vec<(Value, Value)>> = serde_json::from_slice(&output.stdout)?;
    assert!(examples.len() >= 6);
    for frames in examples {
        let mut scene = None;
        for (patch, expected) in frames {
            let next = merge(scene.as_ref(), patch)?;
            assert_eq!(next, expected);
            scene = Some(next);
        }
    }
    Ok(())
}
