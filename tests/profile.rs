use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn cli(command: &str, dir: &Path, request: Option<Value>) -> Option<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_growth-core"))
        .arg(command)
        .arg(dir.join("case.db"))
        .arg(dir.join("config.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(req) = request {
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(json!({"api":2,"request":req}).to_string().as_bytes());
    }
    let result = child.wait_with_output().unwrap();
    if !result.status.success() {
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        return None;
    }
    Some(serde_json::from_slice(&result.stdout).unwrap())
}

fn profile() -> Value {
    serde_json::from_str(include_str!("data/profile.json")).unwrap()
}

fn process() -> Value {
    json!({"op":"process","observation":{
        "task":"job","version":1,"event":"event-1","kind":"failure","note":"synthetic failure","evidence":"test-01"
    }})
}

#[test]
fn arbitrary_host_names_and_judgements_do_not_require_recompilation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut config = profile();
    config["setup"]["scope"] = json!({"app":"new-app","project":"unseen","skill":"independent"});
    config["setup"]["policy"]["allowed"] = json!(["other-operation"]);
    let changed = config.to_string().replace("Every position", "Each field");
    std::fs::write(dir.join("config.json"), changed).unwrap();
    assert_eq!(cli("init", dir, None).unwrap()["scope"]["app"], "new-app");
    let result = cli("call", dir, Some(process())).unwrap();
    assert_eq!(result["state"], "active");
    assert_eq!(
        result["judgement"]["research"],
        "Each field must match, including the last."
    );
    assert_eq!(result["training"], json!({"gain":1}));
    assert!(result.get("steps").is_none());
    for private in ["case-2", "square", "trace-", "alpha", "candidate_is_a"] {
        assert!(!result.to_string().contains(private));
    }
}

#[test]
fn missing_output_holds_and_cannot_be_replaced_via_request_or_profile() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut cfg = profile();
    let file = dir.join("config.json");
    let missing = cfg["outputs"].as_array_mut().unwrap().pop().unwrap();
    std::fs::write(&file, cfg.to_string()).unwrap();
    cli("init", dir, None).unwrap();
    for key in ["measurements", "outputs", "ballot", "reference", "judge"] {
        let mut forged = process();
        forged[key] = json!([missing]);
        assert!(cli("call", dir, Some(forged)).is_none());
    }
    let mut forged = process();
    forged["observation"]["loss"] = json!(0);
    assert!(cli("call", dir, Some(forged)).is_none());
    let before = cli("call", dir, Some(json!({"op":"resolve"}))).unwrap();
    assert_eq!(before["observations"], json!([]));
    assert_eq!(before["reserved"]["trials"], 0);
    assert_eq!(cli("call", dir, Some(process())).unwrap()["state"], "hold");
    std::fs::write(&file, profile().to_string()).unwrap();
    assert!(cli("call", dir, Some(json!({"op":"resolve"}))).is_none());
    std::fs::write(&file, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
    assert_eq!(
        cli("call", dir, Some(json!({"op":"resolve"}))).unwrap()["version"],
        1
    );
}

fn reject_profile_changes(changes: &[fn(&mut Value)]) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for change in changes {
        let mut cfg = profile();
        change(&mut cfg);
        std::fs::write(dir.join("config.json"), cfg.to_string()).unwrap();
        assert!(cli("init", dir, None).is_none());
        assert!(!dir.join("case.db").exists());
    }
}

#[test]
fn ambiguous_or_invalid_cases_and_outputs_rejected_before_creating_database() {
    reject_profile_changes(&[
        |p| p["cases"][0]["input"] = p["cases"][1]["input"].clone(),
        |p| p["cases"][1]["case_id"] = json!("case-1"),
        |p| p["cases"][0]["reference"]["protected"] = json!({}),
        |p| p["outputs"][1]["judgement"] = p["outputs"][0]["judgement"].clone(),
        |p| p["outputs"][2]["evidence"] = p["outputs"][0]["evidence"].clone(),
        |p| p["outputs"][2]["case_id"] = json!("unrelated"),
        |p| p["outputs"][0]["judgement"]["research"] = json!(""),
    ]);
}

#[test]
fn legacy_profiles_scores_and_executable_rules_are_rejected() {
    reject_profile_changes(&[
        |p| p["measurements"] = json!([]),
        |p| p["setup"]["initial"] = json!(["inspect"]),
        |p| p["rules"][0]["proposal"]["steps"] = json!(["compare"]),
        |p| p["rules"][0]["command"] = json!("forbidden"),
        |p| p["outputs"][1]["result"] = json!({"loss":0}),
        |p| p["outputs"][1]["output"]["preserved"] = json!({"invariant":true}),
        |p| p["cases"][0]["reference"]["loss"] = json!(0),
    ]);
}

fn evaluate(config: Value) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
    cli("init", dir, None).unwrap();
    cli("call", dir, Some(process())).unwrap()
}

#[test]
fn judge_counts_actual_differences_missing_and_extra_positions() {
    for (values, gain) in [
        (json!(["alpha"]), 1),
        (json!(["wrong"]), 2),
        (json!(["x", "beta", "y", "z"]), 3),
    ] {
        let mut cfg = profile();
        cfg["outputs"][0]["output"]["values"] = values;
        let result = evaluate(cfg);
        assert_eq!(result["state"], "active");
        assert_eq!(result["training"]["gain"], gain);
    }
    let mut cfg = profile();
    cfg["cases"][0]["reference"]["values"] = json!(["alpha", "gamma"]);
    let result = evaluate(cfg);
    assert_eq!(result["state"], "reject");
    assert_eq!(result["training"]["gain"], -1);
}

#[test]
fn holdout_requires_a_gain_and_all_protected_values() {
    let mut cfg = profile();
    cfg["outputs"][2]["output"] = cfg["outputs"][3]["output"].clone();
    let result = evaluate(cfg);
    assert_eq!(result["state"], "reject");
    assert_eq!(result["reason"], "insufficient_gain");

    let mut cfg = profile();
    cfg["outputs"][3]["output"]["protected"]["invariant"] = json!("circle");
    let result = evaluate(cfg.clone());
    assert_eq!(result["state"], "reject");
    assert_eq!(result["reason"], "protection_failed");

    cfg["outputs"][3]["output"]["protected"] = json!({});
    assert_eq!(evaluate(cfg)["state"], "hold");
}

#[test]
fn manual_proposals_cannot_skip_judging_or_supply_a_ballot() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut cfg = profile();
    let proposal = cfg["rules"][0]["proposal"].take();
    cfg.as_object_mut().unwrap().remove("rules");
    std::fs::write(dir.join("config.json"), cfg.to_string()).unwrap();
    cli("init", dir, None).unwrap();
    let mut record = process();
    record["op"] = json!("record");
    cli("call", dir, Some(record)).unwrap();
    let propose = json!({"op":"propose","event":"event-1","proposal":proposal});
    let mut forged = propose.clone();
    forged["proposal"]["judgement"]["allowed"] = json!(["write"]);
    assert!(cli("call", dir, Some(forged)).is_none());
    assert_eq!(cli("call", dir, Some(propose)).unwrap()["state"], "pending");
    let activate = json!({"op":"activate","candidate":2});
    assert_eq!(
        cli("call", dir, Some(activate.clone())).unwrap()["state"],
        "pending"
    );
    let forged = json!({"op":"evaluate","candidate":2,"ballot":{"a":{"loss":0},"b":{"loss":1}}});
    assert!(cli("call", dir, Some(forged)).is_none());
    let result = cli("call", dir, Some(json!({"op":"evaluate","candidate":2}))).unwrap();
    assert_eq!(result["state"], "accept");
    assert_eq!(result["training"], json!({"gain":1}));
    assert_eq!(cli("call", dir, Some(activate)).unwrap()["state"], "active");
}

#[test]
fn library_rejects_legacy_databases_and_unbound_access_to_a_profile() {
    use growth_core::{Core, Setup};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let setup: Setup = serde_json::from_value(profile()["setup"].clone()).unwrap();
    std::fs::write(dir.join("config.json"), profile().to_string()).unwrap();
    cli("init", dir, None).unwrap();
    assert!(Core::open(&dir.join("case.db"), &setup.scope).is_err());
    for version in [1, 2] {
        let legacy = dir.join(format!("v{version}.db"));
        Core::create(&legacy, &setup).unwrap();
        let db = rusqlite::Connection::open(&legacy).unwrap();
        db.pragma_update(None, "user_version", version).unwrap();
        assert!(Core::open(&legacy, &setup.scope).is_err());
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            version
        );
    }
}
