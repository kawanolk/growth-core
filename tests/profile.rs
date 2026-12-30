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
            .write_all(json!({"api":1,"request":req}).to_string().as_bytes());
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
fn arbitrary_host_names_and_operations_do_not_require_recompilation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut config = profile();
    config["setup"]["scope"] = json!({"app":"new-app","project":"unseen","skill":"independent"});
    let changed = config
        .to_string()
        .replace("step-a", "operation-x")
        .replace("step-b", "operation-y");
    std::fs::write(dir.join("config.json"), changed).unwrap();
    assert_eq!(cli("init", dir, None).unwrap()["scope"]["app"], "new-app");
    let result = cli("call", dir, Some(process())).unwrap();
    assert_eq!(result["state"], "active");
    assert_eq!(result["steps"], json!(["operation-x", "operation-y"]));
}

#[test]
fn cannot_replace_measurements_or_inject_them_via_the_request() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut cfg = profile();
    let file = dir.join("config.json");
    cfg["measurements"].as_array_mut().unwrap().pop();
    std::fs::write(&file, cfg.to_string()).unwrap();
    cli("init", dir, None).unwrap();
    let mut forged = process();
    forged["measurements"] = profile()["measurements"].clone();
    assert!(cli("call", dir, Some(forged)).is_none());
    assert_eq!(cli("call", dir, Some(process())).unwrap()["state"], "hold");
    std::fs::write(&file, profile().to_string()).unwrap();
    assert!(cli("call", dir, Some(json!({"op":"resolve"}))).is_none());
    std::fs::write(&file, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
    assert_eq!(
        cli("call", dir, Some(json!({"op":"resolve"}))).unwrap()["version"],
        1
    );
}

#[test]
fn ambiguous_measurement_rejected_before_creating_database() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut cfg = profile();
    cfg["measurements"][1] = cfg["measurements"][0].clone();
    std::fs::write(dir.join("config.json"), cfg.to_string()).unwrap();
    assert!(cli("init", dir, None).is_none());
    assert!(!dir.join("case.db").exists());
}

#[test]
fn library_preserves_legacy_open_and_rejects_unbound_access_to_a_profile() {
    use growth_core::{Core, Setup};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let setup: Setup = serde_json::from_value(profile()["setup"].clone()).unwrap();
    std::fs::write(dir.join("config.json"), profile().to_string()).unwrap();
    cli("init", dir, None).unwrap();
    assert!(Core::open(&dir.join("case.db"), &setup.scope).is_err());
    let legacy = dir.join("v1.db");
    Core::create(&legacy, &setup).unwrap();
    let db = rusqlite::Connection::open(&legacy).unwrap();
    db.execute_batch("ALTER TABLE identity DROP COLUMN binding; PRAGMA user_version=1;")
        .unwrap();
    drop(db);
    Core::open(&legacy, &setup.scope).unwrap();
    assert!(Core::open_bound(&legacy, &setup.scope, b"different").is_err());
}
