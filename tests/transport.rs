#![cfg(feature = "mcp")]

use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const PROFILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/profile.json");

fn drain(mut pipe: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes).unwrap();
    bytes
}

// Drain both pipes while writing. Close stdin to signal EOF, then reap the
// child even if it fails to terminate within the test deadline.
fn invoke(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_growth-core"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    thread::scope(|s| {
        let writer = s.spawn(move || stdin.write_all(input.as_bytes()));
        let out = s.spawn(move || drain(stdout));
        let err = s.spawn(move || drain(stderr));
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > Duration::from_secs(15) {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("{} did not exit after EOF", args[0]);
            }
            thread::sleep(Duration::from_millis(5));
        };
        let written = writer.join().unwrap();
        if status.success() {
            written.unwrap();
        }
        Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        }
    })
}

fn success(args: &[&str], input: &str) -> String {
    let output = invoke(args, input);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn failure(args: &[&str], input: &str) -> String {
    let output = invoke(args, input);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let err: Value = serde_json::from_slice(&output.stderr).unwrap();
    let message = err["error"].as_str().unwrap();
    assert!(!message.contains("private"));
    message.into()
}

fn open_session(version: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion": version, "capabilities": {}, "clientInfo":{"name":"test","version":"1"}
    }})
}

fn call(id: u32, input: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
           "params":{"name":"growth_core","arguments":input}})
}

fn lines(messages: &[Value]) -> String {
    messages.iter().map(|m| format!("{m}\r\n")).collect()
}

fn mcp(db: &str, input: &str) -> Vec<Value> {
    let stream = success(&["mcp", db, PROFILE], input);
    assert!(stream.ends_with('\n'));
    stream
        .lines()
        .map(|line| {
            let msg: Value = serde_json::from_str(line).unwrap();
            assert_eq!(msg["jsonrpc"], "2.0");
            msg
        })
        .collect()
}

#[test]
fn cli_matches_mcp_tool_and_schema() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("架空案件.db");
    let db = path.to_str().unwrap();
    let init = success(&["init", db, PROFILE], "");
    let init: Value = serde_json::from_str(&init).unwrap();
    assert_eq!(init["initialized"], true);
    assert_eq!(init["scope"]["project"], "example");
    let schema: Value = serde_json::from_str(&success(&["schema"], "")).unwrap();
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["properties"]["api"]["const"], 2);
    let host: Value = serde_json::from_str(&success(&["profile-schema"], "")).unwrap();
    let properties = host["properties"].as_object().unwrap();
    assert!(properties.contains_key("cases") && properties.contains_key("outputs"));
    assert!(!properties.contains_key("measurements"));
    let record = json!({"api":2,"request":{"op":"record","observation":{
        "event":"example-1","task":"example-task","version":1,
        "kind":"failure","note":"架空の例\n二行目"
    }}});
    success(&["call", db, PROFILE], &record.to_string());
    let input = json!({"api":2,"request":{"op":"resolve","query":"架空の例"}});
    let cli = success(&["call", db, PROFILE], &input.to_string());
    assert_eq!(cli.lines().count(), 1);
    let result: Value = serde_json::from_str(&cli).unwrap();
    assert_eq!(result["observations"][0]["note"], "架空の例\n二行目");
    let replies = mcp(
        db,
        &lines(&[
            open_session("2025-11-25"),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":"確認","method":"ping"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            call(3, input),
            call(4, record),
        ]),
    );
    assert_eq!(replies.len(), 5);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(replies[0]["result"]["capabilities"], json!({"tools":{}}));
    assert_eq!(replies[1]["id"], "確認");
    assert_eq!(replies[1]["result"], json!({}));
    let tools = replies[2]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "growth_core");
    assert!(tools[0]["description"].as_str().unwrap().contains("api 2"));
    assert_eq!(tools[0]["inputSchema"], schema);
    assert_eq!(replies[3]["id"], 3);
    let tool = &replies[3]["result"];
    assert_eq!(tool["isError"], false);
    assert_eq!(tool["structuredContent"], result);
    assert_eq!(tool["content"][0]["text"], result.to_string());
    assert_eq!(replies[4]["result"]["structuredContent"]["duplicate"], true);
}

#[test]
fn cli_rejects_bad_input_and_wrong_scope_without_exposing_paths() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private.db");
    let db = path.to_str().unwrap();
    let resolve = r#"{"api":2,"request":{"op":"resolve"}}"#;
    success(&["init", db, PROFILE], "");
    let mut profile: Value = serde_json::from_slice(&fs::read(PROFILE).unwrap()).unwrap();
    profile["setup"]["scope"]["project"] = json!("private-other");
    let other_path = temp.path().join("private-profile.json");
    fs::write(&other_path, profile.to_string()).unwrap();
    let other = other_path.to_str().unwrap();
    // Confirm the modified profile works on its own database.
    let other_db = temp.path().join("other.db");
    success(&["init", other_db.to_str().unwrap(), other], "");
    failure(&["call", db, other], resolve);
    failure(&["mcp", db, other], "");
    let args = ["call", db, PROFILE];
    failure(&args, r#"{"api":1,"request":{"op":"resolve"}}"#);
    failure(&args, &format!("{resolve}\n{resolve}"));
    failure(
        &args,
        r#"{"api":2,"request":{"op":"resolve","project":"private"}}"#,
    );
    failure(&args, &" ".repeat(1024 * 1024 + 1));
    success(&args, resolve);
}

#[test]
fn mcp_rejects_old_api_and_caller_supplied_judging_data() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixed.db");
    let db = path.to_str().unwrap();
    success(&["init", db, PROFILE], "");
    let input = json!({"api":2,"request":{"op":"resolve"}});
    let mut forged = call(5, input.clone());
    forged["params"]["measurements"] = json!([{"loss":0}]);
    let replies = mcp(
        db,
        &lines(&[
            open_session("2025-11-25"),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            call(2, json!({"api":1,"request":{"op":"resolve"}})),
            call(
                3,
                json!({"api":2,"request":{"op":"resolve","ballot":{"a":{"loss":0}}}}),
            ),
            call(
                4,
                json!({"api":2,"request":{"op":"resolve"},"judge":"private"}),
            ),
            forged,
            call(6, input),
        ]),
    );
    assert_eq!(replies.len(), 6);
    for reply in &replies[1..4] {
        assert_eq!(reply["result"]["isError"], true);
    }
    assert_eq!(replies[4]["error"]["code"], -32602);
    assert_eq!(replies[5]["result"]["structuredContent"]["api"], 2);
    assert!(!format!("{replies:?}").contains("private"));
}

#[test]
fn mcp_recovers_from_bad_frames_and_separates_tool_errors() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private.db");
    let db = path.to_str().unwrap();
    success(&["init", db, PROFILE], "");
    let oversize = " ".repeat(1024 * 1024 + 2);
    let ping = json!({"jsonrpc":"2.0","id":50,"method":"ping"});
    let mut stream = format!("{{\n{oversize}{ping}\n");
    stream += &lines(&[
        open_session("unsupported"),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","method":"notifications/unknown"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"private"}}),
        call(
            4,
            json!({"api":2,"request":{"op":"resolve","scope":"private"}}),
        ),
        call(5, json!({"api":99,"request":{"op":"resolve"}})),
        json!({"jsonrpc":"2.0","id":6,"method":"unknown"}),
        json!({"jsonrpc":"2.0","id":null,"method":"ping"}),
        ping.clone(),
    ]);
    stream += &ping.to_string(); // EOF before the final delimiter.
    let replies = mcp(db, &stream);
    assert_eq!(replies.len(), 10);
    assert!(!format!("{replies:?}").contains("private"));
    assert_eq!(replies[0]["error"]["code"], -32700);
    assert_eq!(replies[1]["error"]["code"], -32600);
    assert_eq!(replies[2]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(replies[3]["error"]["code"], -32002);
    assert_eq!(replies[4]["error"]["code"], -32602);
    assert_eq!(replies[5]["result"]["isError"], true);
    assert_eq!(replies[6]["result"]["isError"], true);
    assert_eq!(replies[7]["error"]["code"], -32601);
    assert_eq!(replies[8]["error"]["code"], -32600);
    assert_eq!(replies[9]["id"], 50);
}

#[test]
fn mcp_improvement_survives_restart_and_only_host_can_restore() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("mcp.db");
    let db = path.to_str().unwrap();
    success(&["init", db, PROFILE], "");
    let version = || {
        let output = success(
            &["call", db, PROFILE],
            r#"{"api":2,"request":{"op":"resolve"}}"#,
        );
        serde_json::from_str::<Value>(&output).unwrap()["version"].clone()
    };
    assert_eq!(version(), 1);
    let replies = mcp(
        db,
        &lines(&[
            open_session("2025-11-25"),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            call(
                2,
                json!({"api":2,"request":{"op":"process","observation":{
                    "event":"a","task":"t","version":1,"kind":"failure",
                    "note":"Result needs improvement","evidence":"trace"}}}),
            ),
            call(
                3,
                json!({"api":2,"request":{"op":"rollback","generation":2,"reason":"x"}}),
            ),
        ]),
    );
    let adopted = &replies[1]["result"]["structuredContent"];
    assert_eq!(adopted["state"], "active");
    assert_eq!(adopted["training"], json!({"gain":1}));
    assert!(adopted["judgement"].is_object());
    for private in ["case-2", "square", "trace-", "alpha", "candidate_is_a"] {
        assert!(!format!("{replies:?}").contains(private));
    }
    assert_eq!(replies[2]["result"]["isError"], true);
    assert_eq!(version(), 2);
    success(&["restore", db, PROFILE, "2", "review"], "");
    assert_eq!(version(), 1);
}
