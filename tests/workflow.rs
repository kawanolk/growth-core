mod support;

use growth_core::*;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
};
use support::{Fixture, fixture};
use tempfile::TempDir;

struct Project {
    path: PathBuf,
    core: Core,
    app: Fixture,
    setup: Setup,
    _temp: TempDir,
}

fn project(name: &str) -> Project {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("scoped.db");
    let (setup, app) = fixture(name, "synthetic").unwrap();
    let core = Core::create(&path, &setup).unwrap();
    Project {
        path,
        core,
        app,
        setup,
        _temp: temp,
    }
}
fn input(request: Value) -> Input {
    serde_json::from_value(json!({"api":1,"request":request})).unwrap()
}
fn failure(event: &str) -> Value {
    json!({"event":event,"task":event,"kind":"failure","version":1,"note":"observed loss","evidence":"trace-1"})
}
impl Project {
    fn call(&mut self, request: Value) -> Value {
        self.core.run(&self.app, input(request)).unwrap()
    }
    fn record(&mut self, event: &str) -> Value {
        self.call(json!({"op":"record","observation":failure(event)}))
    }
    fn propose(&mut self, event: &str, step: &str) -> Value {
        self.call(json!({"op":"propose","event":event,"proposal":{"hypothesis":"fix loss","steps":["baseline",step]}}))
    }
    fn resolve(&mut self) -> Value {
        self.call(json!({"op":"resolve"}))
    }
    fn reopen(&mut self) {
        self.core = Core::open(&self.path, &self.setup.scope).unwrap()
    }
}

#[test]
fn two_apps_full_cycle_replay_and_pinned_sessions() {
    for (name, loss, other) in [("hair", 7, 16), ("document", 1, 3)] {
        let mut p = project(name);
        let old = p.call(json!({"op":"begin","task":"ongoing"}));
        let event = json!({"op":"process","observation":failure("first")});
        let result = p.call(event.clone());
        assert_eq!(result["state"], "active");
        assert_eq!(result["training"]["gain"], loss);
        assert_eq!(result["version"], 2);
        assert_eq!(
            p.core.report(2).unwrap().unwrap().holdout.unwrap().gain,
            other
        );
        p.reopen();
        let resolved = p.resolve();
        assert_eq!(resolved["version"], 2);
        assert_eq!(resolved["basis"]["event"], "first");
        assert_eq!(resolved["basis"]["reason"], "criteria_met");
        assert!(!resolved.to_string().contains(&p.setup.policy.holdout));
        assert_eq!(p.call(json!({"op":"begin","task":"ongoing"})), old);
        assert_eq!(p.call(json!({"op":"begin","task":"next"}))["version"], 2);
        assert_eq!(
            p.call(json!({"op":"diff","from":1,"to":2}))["changes"][0]["to"],
            "repair"
        );
        assert_eq!(p.call(event.clone())["state"], "active");
        assert_eq!(p.resolve()["reserved"]["trials"], 1);
        assert_eq!(p.core.rollback(2, "later defect").unwrap()["version"], 1);
        assert!(p.core.rollback(2, "duplicate").is_err());
        p.reopen();
        assert_eq!(p.call(event)["state"], "retired");
        assert_eq!(p.resolve()["generation"], 3);
        let mut late = failure("late");
        late["task"] = json!("ongoing");
        assert_eq!(
            p.call(json!({"op":"process","observation":late}))["reason"],
            "stale"
        );
        assert_eq!(p.resolve()["observations"].as_array().unwrap().len(), 2);
        assert_eq!(p.core.report(2).unwrap().unwrap().decision, "accept");
        let audit = p.call(json!({"op":"history","limit":50}));
        assert!(audit.to_string().contains("later defect"));
    }
}

#[test]
fn schema_boundaries_and_project_isolation() {
    let mut p = project("hair");
    for illegal in [
        json!({"op":"approve_policy"}),
        json!({"op":"rollback","generation":1,"reason":"x"}),
        json!({"op":"resolve","project":"other"}),
        json!({"op":"resolve","role":"admin"}),
        json!({"op":"evaluate","candidate":1,"score":100}),
        json!({"op":"activate","candidate":1,"max_loss":999}),
        json!({"op":"propose","event":"x","proposal":{"hypothesis":"x","steps":["repair"],"allowed":["edit"]}}),
    ] {
        assert!(serde_json::from_value::<Input>(json!({"api":1,"request":illegal})).is_err())
    }
    let mut bad = input(json!({"op":"resolve"}));
    bad.api = 2;
    assert!(p.core.run(&p.app, bad).is_err());
    let mut other = p.setup.scope.clone();
    other.project = "different".into();
    assert!(Core::open(&p.path, &other).is_err());
    assert!(Core::create(&p.path, &p.setup).is_err());
    p.record("secret-note");
    let mut q = project("document");
    assert!(!q.resolve().to_string().contains("secret-note"));
    let db = rusqlite::Connection::open(&p.path).unwrap();
    assert!(db.execute("UPDATE identity SET roots='{}'", []).is_err());
    assert_eq!(
        p.resolve()["roots"]["/project-goals"],
        "how do you measure success of the overall project and its subsystems?"
    );
    db.execute_batch("DROP TRIGGER lock_identity; UPDATE identity SET roots='{}';")
        .unwrap();
    assert!(Core::open(&p.path, &p.setup.scope).is_err());
    assert!(p.core.run(&p.app, input(json!({"op":"resolve"}))).is_err());
}

#[test]
fn missing_evidence_rejection_and_correction() {
    let mut p = project("hair");
    let mut o = failure("no-proof");
    o["evidence"] = Value::Null;
    assert_eq!(
        p.call(json!({"op":"process","observation":o}))["reason"],
        "missing_evidence"
    );
    assert_eq!(p.record("retry")["duplicate"], false);
    assert_eq!(p.record("retry")["duplicate"], true);
    let mut conflict = failure("retry");
    conflict["note"] = json!("altered");
    assert!(
        p.core
            .run(&p.app, input(json!({"op":"record","observation":conflict})))
            .is_err()
    );
    assert!(p.core.run(&p.app,input(json!({"op":"propose","event":"retry","proposal":{"hypothesis":"untrusted","steps":["admin"]}}))).is_err());
    for (step, reason) in [
        ("noop", "insufficient_gain"),
        ("overcorrect", "protection_failed"),
    ] {
        let v = p.propose("retry", step)["version"].clone();
        let r = p.call(json!({"op":"evaluate","candidate":v}));
        assert_eq!(r["reason"], reason);
        assert_eq!(
            p.call(json!({"op":"activate","candidate":v}))["state"],
            "reject"
        );
    }
    let v = p.propose("retry", "repair")["version"].clone();
    assert_eq!(
        p.call(json!({"op":"activate","candidate":v}))["state"],
        "pending"
    );
    assert_eq!(
        p.call(json!({"op":"evaluate","candidate":v}))["state"],
        "accept"
    );
    p.call(json!({"op":"record","observation":{"kind":"correction","version":1,"task":"retry","event":"corrected","note":"wrong sample","corrects":"retry"}}));
    assert_eq!(
        p.call(json!({"op":"activate","candidate":v}))["state"],
        "stale"
    );
    assert_eq!(p.resolve()["version"], 1);
    assert_eq!(
        p.call(json!({"op":"resolve","query":"sample"}))["observations"][0]["event"],
        "corrected"
    );
}

#[test]
fn competing_acceptances_are_serialized() {
    let mut p = project("document");
    let barrier = Arc::new(Barrier::new(2));
    let mut jobs = vec![];
    for event in ["one", "two"] {
        p.record(event);
        let v = p.propose(event, "repair")["version"].clone();
        assert_eq!(
            p.call(json!({"op":"evaluate","candidate":v}))["state"],
            "accept"
        );
        let mut core = Core::open(&p.path, &p.setup.scope).unwrap();
        let app = p.app;
        let wait = barrier.clone();
        jobs.push(thread::spawn(move || {
            wait.wait();
            let result = core
                .run(&app, input(json!({"op":"activate","candidate":v})))
                .unwrap();
            result["state"].as_str().unwrap().to_owned()
        }));
    }
    let mut states: Vec<_> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
    states.sort();
    assert_eq!(states, ["active", "stale"]);
    assert_eq!(p.resolve()["generation"], 2);
}

#[test]
fn policy_revision_invalidates_pending_research() {
    let mut p = project("hair");
    p.record("a");
    p.propose("a", "repair");
    let mut policy = p.setup.policy.clone();
    policy.min_gain = 100;
    assert_eq!(
        p.core
            .approve_policy(1, &policy, "user changed success metric")
            .unwrap(),
        2
    );
    assert!(
        p.core
            .approve_policy(1, &p.setup.policy, "stale approval")
            .is_err()
    );
    assert_eq!(
        p.call(json!({"op":"evaluate","candidate":2}))["state"],
        "stale"
    );
    assert_eq!(
        p.call(json!({"op":"process","observation":failure("b")}))["state"],
        "reject"
    );
}

struct Probe {
    cost: Estimate,
    slow: bool,
}
impl Adapter for Probe {
    fn estimate(&self) -> Estimate {
        self.cost
    }
    fn evaluator(&self) -> &str {
        "hair-projection-v1"
    }
    fn suggest(&self, _: &[String], _: &Observation, _: &[Observation]) -> Option<Proposal> {
        Some(Proposal {
            hypothesis: "probe".into(),
            steps: vec!["baseline".into(), "repair".into()],
        })
    }
    fn measure(&self, _: &str, _: &[String]) -> Option<Measurement> {
        if self.slow {
            thread::sleep(std::time::Duration::from_millis(20))
        }
        None
    }
}

#[test]
fn budget_is_reserved_across_restarts_and_missing_measurements_hold() {
    for limited in ["memory", "tokens", "cost", "trials", "time"] {
        let mut p = project("hair");
        let mut policy = p.setup.policy.clone();
        policy.budget = Budget {
            trials: if limited == "trials" { 1 } else { 3 },
            timeout_ms: if limited == "time" { 5 } else { 2000 },
            memory_kib: if limited == "memory" { 10 } else { 20000 },
            tokens: if limited == "tokens" { 3 } else { 100 },
            micro_usd: if limited == "cost" { 5 } else { 100 },
        };
        p.core.approve_policy(1, &policy, "budget test").unwrap();
        let app = Probe {
            cost: Estimate {
                memory_kib: 100,
                tokens: 2,
                micro_usd: 4,
            },
            slow: limited == "time",
        };
        let run = |p: &mut Project, id: &str| {
            p.core
                .run(
                    &app,
                    input(json!({"op":"process","observation":failure(id)})),
                )
                .unwrap()
        };
        let first = run(&mut p, "test");
        assert_eq!(first["state"], "hold");
        assert_eq!(
            first["reason"],
            match limited {
                "time" => "timeout",
                "memory" => "budget",
                _ => "missing_measurement",
            }
        );
        p.reopen();
        if limited != "time" {
            assert_eq!(run(&mut p, "next")["reason"], "budget")
        }
        assert_eq!(p.resolve()["version"], 1);
    }
}

struct Crash;
impl Adapter for Crash {
    fn evaluator(&self) -> &str {
        "hair-projection-v1"
    }
    fn suggest(&self, _: &[String], _: &Observation, _: &[Observation]) -> Option<Proposal> {
        Some(Proposal {
            hypothesis: "run".into(),
            steps: vec!["baseline".into(), "repair".into()],
        })
    }
    fn measure(&self, _: &str, _: &[String]) -> Option<Measurement> {
        std::process::exit(73)
    }
}

#[test]
fn interrupted_worker_does_not_activate_or_double_charge() {
    const MARKER: &str = "GROWTH_TEST_CRASH_DB";
    if let Some(path) = std::env::var_os(MARKER) {
        let (setup, _) = fixture("hair", "synthetic").unwrap();
        let mut c = Core::open(std::path::Path::new(&path), &setup.scope).unwrap();
        c.run(
            &Crash,
            input(json!({"op":"process","observation":failure("crash")})),
        )
        .unwrap();
        panic!("expected exit")
    }
    let mut p = project("hair");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "interrupted_worker_does_not_activate_or_double_charge",
        ])
        .env(MARKER, &p.path)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    p.reopen();
    assert_eq!(p.resolve()["version"], 1);
    assert_eq!(p.core.recover_interrupted("child exited").unwrap(), 1);
    let retry = p.call(json!({"op":"evolve","event":"crash"}));
    assert_eq!(retry["reason"], "interrupted");
    assert_eq!(p.resolve()["reserved"]["trials"], 1);
    assert_eq!(
        p.call(json!({"op":"process","observation":failure("fresh")}))["state"],
        "active"
    );
}

#[test]
fn restored_skill_is_not_silently_reapplied() {
    let mut p = project("document");
    p.call(json!({"op":"process","observation":failure("first")}));
    p.core.rollback(2, "unseen side effect").unwrap();
    let retry = p.call(json!({"op":"process","observation":failure("second")}));
    assert_eq!(retry["reason"], "prior_counterexample");
    assert_eq!(p.resolve()["version"], 1);
}

#[test]
fn host_without_core_keeps_its_original_implementation() {
    let p = project("document");
    for path in [
        p.path.with_file_name("absent"),
        p.path.with_file_name("corrupt"),
    ] {
        if path.ends_with("corrupt") {
            std::fs::write(&path, b"broken").unwrap()
        }
        let steps = Core::open(&path, &p.setup.scope)
            .and_then(|mut core| core.run(&p.app, input(json!({"op":"resolve"}))))
            .ok()
            .and_then(|r| serde_json::from_value::<Steps>(r["steps"].clone()).ok())
            .unwrap_or_else(|| p.setup.initial.clone());
        assert_eq!(
            p.app
                .measure(&p.setup.policy.training, &steps)
                .unwrap()
                .loss,
            1
        );
    }
}
