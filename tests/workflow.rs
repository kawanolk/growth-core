mod support;

use growth_core::*;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
};
use support::{BROAD, Fixture, LOCAL, UNCHANGED, fixture, revised};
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
    serde_json::from_value(json!({"api":API_VERSION,"request":request})).unwrap()
}
fn failure(event: &str) -> Value {
    json!({"event":event,"task":event,"kind":"failure","version":1,"note":"observed loss","evidence":"trace-1"})
}
impl Project {
    fn call(&mut self, request: Value) -> Value {
        self.core.run(&self.app.adapter(), input(request)).unwrap()
    }
    fn record(&mut self, event: &str) -> Value {
        self.call(json!({"op":"record","observation":failure(event)}))
    }
    fn propose(&mut self, event: &str, note: &str) -> Value {
        let judgement = revised(&self.setup.initial, note);
        self.call(json!({"op":"propose","event":event,"proposal":{"hypothesis":"fix loss","judgement":judgement}}))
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
        assert_eq!(result["training"], json!({"gain":loss}));
        assert!(result.get("holdout").is_none());
        assert_eq!(result["version"], 2);
        assert_eq!(
            p.core.report(2).unwrap().unwrap().holdout.unwrap().gain,
            other
        );
        p.reopen();
        let resolved = p.resolve();
        assert_eq!(resolved["version"], 2);
        assert_eq!(
            resolved["judgement"],
            json!(revised(&p.setup.initial, LOCAL))
        );
        assert_eq!(old["judgement"], json!(p.setup.initial));
        assert_eq!(resolved["basis"]["event"], "first");
        assert_eq!(resolved["basis"]["reason"], "criteria_met");
        assert!(!resolved.to_string().contains(&p.setup.policy.holdout));
        assert_eq!(p.call(json!({"op":"begin","task":"ongoing"})), old);
        assert_eq!(p.call(json!({"op":"begin","task":"next"}))["version"], 2);
        assert_eq!(
            p.call(json!({"op":"diff","from":1,"to":2}))["changes"],
            json!([{"field":"research","from":p.setup.initial.research,"to":LOCAL}])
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

struct RecordingJudge<'a> {
    inner: &'a dyn Judge,
    received: RefCell<Vec<BlindPair>>,
}

impl Judge for RecordingJudge<'_> {
    fn evaluator(&self) -> &str {
        self.inner.evaluator()
    }

    fn judge(&self, pair: &BlindPair) -> Option<Ballot> {
        self.received.borrow_mut().push(pair.clone());
        self.inner.judge(pair)
    }
}

#[test]
fn manual_and_automatic_revisions_both_require_four_anonymous_ballots() {
    for automatic in [false, true] {
        let mut p = project("document");
        p.record("loss");
        let request = if automatic {
            json!({"op":"evolve","event":"loss"})
        } else {
            let version = p.propose("loss", LOCAL)["version"].clone();
            json!({"op":"evaluate","candidate":version})
        };
        let mut adapter = p.app.adapter();
        let judge = RecordingJudge {
            inner: adapter.judge,
            received: RefCell::new(Vec::new()),
        };
        adapter.judge = &judge;
        let result = p.core.run(&adapter, input(request.clone())).unwrap();
        assert_eq!(result["state"], if automatic { "active" } else { "accept" });
        // Replaying the same request must reuse the completed trial.
        p.core.run(&adapter, input(request)).unwrap();
        let pairs = judge.received.borrow();
        assert_eq!(pairs.len(), 4);
        let current = &p.setup.initial;
        let candidate = revised(current, LOCAL);
        for case in [&p.setup.policy.training, &p.setup.policy.holdout] {
            let left = adapter.runner.run(case, current).unwrap();
            let right = adapter.runner.run(case, &candidate).unwrap();
            assert_ne!(left.output, right.output);
            let mut pair = BlindPair {
                input: left.input,
                a: left.output,
                b: right.output,
            };
            assert!(pairs.contains(&pair));
            std::mem::swap(&mut pair.a, &mut pair.b);
            assert!(pairs.contains(&pair));
        }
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
        json!({"op":"propose","event":"x","proposal":{"hypothesis":"x","steps":["repair"]}}),
        json!({"op":"propose","event":"x","proposal":{"hypothesis":"x","judgement":p.setup.initial,"allowed":["edit"]}}),
        json!({"op":"propose","event":"x","proposal":{"hypothesis":"x","judgement":{"principle":"p","goal":"g","research":"r","steps":["admin"]}}}),
        json!({"op":"evaluate","candidate":1,"ballot":{"a":0,"b":1}}),
    ] {
        assert!(
            serde_json::from_value::<Input>(json!({"api":API_VERSION,"request":illegal})).is_err()
        )
    }
    let mut bad = input(json!({"op":"resolve"}));
    bad.api = 1;
    assert!(p.core.run(&p.app.adapter(), bad).is_err());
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
    assert!(
        p.core
            .run(&p.app.adapter(), input(json!({"op":"resolve"})))
            .is_err()
    );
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
            .run(
                &p.app.adapter(),
                input(json!({"op":"record","observation":conflict}))
            )
            .is_err()
    );
    let invalid = revised(&p.setup.initial, "");
    let bad = json!({"op":"propose","event":"retry","proposal":{"hypothesis":"untrusted","judgement":invalid}});
    assert!(p.core.run(&p.app.adapter(), input(bad)).is_err());
    for (note, reason) in [
        (UNCHANGED, "insufficient_gain"),
        (BROAD, "protection_failed"),
    ] {
        let v = p.propose("retry", note)["version"].clone();
        let r = p.call(json!({"op":"evaluate","candidate":v}));
        assert_eq!(r["reason"], reason);
        assert_eq!(
            p.call(json!({"op":"activate","candidate":v}))["state"],
            "reject"
        );
    }
    let v = p.propose("retry", LOCAL)["version"].clone();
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
        let v = p.propose(event, LOCAL)["version"].clone();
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
                .run(
                    &app.adapter(),
                    input(json!({"op":"activate","candidate":v})),
                )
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
    p.propose("a", LOCAL);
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
    slow: bool,
}
impl Runner for Probe {
    fn run(&self, _: &str, _: &Judgement) -> Option<Artifact> {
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
        let probe = Probe {
            slow: limited == "time",
        };
        let run = |p: &mut Project, id: &str| {
            let mut adapter = p.app.adapter();
            adapter.runner = &probe;
            adapter.estimate = Estimate {
                memory_kib: 100,
                tokens: 2,
                micro_usd: 4,
            };
            p.core
                .run(
                    &adapter,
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
impl Runner for Crash {
    fn run(&self, _: &str, _: &Judgement) -> Option<Artifact> {
        std::process::exit(73)
    }
}

#[test]
fn interrupted_worker_does_not_activate_or_double_charge() {
    const MARKER: &str = "GROWTH_TEST_CRASH_DB";
    if let Some(path) = std::env::var_os(MARKER) {
        let (setup, app) = fixture("hair", "synthetic").unwrap();
        let mut adapter = app.adapter();
        adapter.runner = &Crash;
        let mut c = Core::open(std::path::Path::new(&path), &setup.scope).unwrap();
        c.run(
            &adapter,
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
    let adapter = p.app.adapter();
    for path in [
        p.path.with_file_name("absent"),
        p.path.with_file_name("corrupt"),
    ] {
        if path.ends_with("corrupt") {
            std::fs::write(&path, b"broken").unwrap()
        }
        let judgement = Core::open(&path, &p.setup.scope)
            .and_then(|mut core| core.run(&adapter, input(json!({"op":"resolve"}))))
            .ok()
            .and_then(|r| serde_json::from_value::<Judgement>(r["judgement"].clone()).ok())
            .unwrap_or_else(|| p.setup.initial.clone());
        assert_eq!(judgement, p.setup.initial);
        let rendered = adapter
            .runner
            .run(&p.setup.policy.training, &judgement)
            .unwrap();
        let pair = BlindPair {
            input: rendered.input,
            a: rendered.output.clone(),
            b: rendered.output,
        };
        assert_eq!(adapter.judge.judge(&pair).unwrap().a.loss, 1);
    }
}
