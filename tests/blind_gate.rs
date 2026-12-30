//! End-to-end contract tests independent of the bundled CLI or example domains.
use growth_core::*;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::cell::RefCell;
use tempfile::TempDir;

fn judgement(research: &str) -> Judgement {
    Judgement {
        principle: "Protect continuity".into(),
        goal: "Recognize the whole result".into(),
        research: research.into(),
    }
}
fn setup() -> Setup {
    Setup {
        scope: Scope {
            app: "alpha".into(),
            project: "scope-A".into(),
            skill: "analysis".into(),
        },
        policy: Policy {
            goal: "reliable analysis".into(),
            objective: "minimize omissions".into(),
            constraints: vec![],
            metric: "omissions".into(),
            unit: "count".into(),
            max_loss: 3,
            min_gain: 1,
            protected: vec!["invariant".into()],
            evaluator: "independent-v1".into(),
            training: "internal-primary".into(),
            holdout: "internal-secondary".into(),
            allowed: vec!["inspect".into()],
            budget: Budget {
                trials: 10,
                timeout_ms: 2000,
                memory_kib: 32768,
                tokens: 0,
                micro_usd: 0,
            },
        },
        principles: vec![],
        initial: judgement("prior reasoning"),
    }
}
struct Proposer;
impl Planner for Proposer {
    fn plan(
        &self,
        ctx: &Research,
        _: &Judgement,
        _: &Observation,
        _: &[Observation],
    ) -> Option<Proposal> {
        assert_eq!(ctx.roots, roots());
        assert!(
            !serde_json::to_string(ctx)
                .unwrap()
                .contains("internal-secondary")
        );
        Some(Proposal {
            hypothesis: "inspect unseen variation".into(),
            judgement: judgement("new reasoning"),
        })
    }
}
struct Producer;
impl Runner for Producer {
    fn run(&self, case: &str, skill: &Judgement) -> Option<Artifact> {
        let first = case == "internal-primary";
        let revised = skill.research != "prior reasoning";
        Some(Artifact {
            input: if first { "red" } else { "blue" }.into(),
            output: if revised { "complete" } else { "partial" }.into(),
            evidence: format!("priv-{case}-{revised}"),
        })
    }
}
#[derive(Default)]
struct Reader {
    seen: RefCell<Vec<BlindPair>>,
    position_bias: bool,
    tie_on_second: bool,
}
impl Judge for Reader {
    fn evaluator(&self) -> &str {
        "independent-v1"
    }
    fn judge(&self, pair: &BlindPair) -> Option<Ballot> {
        let wire = serde_json::to_value(pair).unwrap();
        assert_eq!(wire.as_object().unwrap().len(), 3);
        assert!(matches!(pair.input.as_str(), "red" | "blue"));
        assert!(matches!(
            (pair.a.as_str(), pair.b.as_str()),
            ("partial", "complete") | ("complete", "partial")
        ));
        self.seen.borrow_mut().push(pair.clone());
        let score = |value: &str| Score {
            loss: u32::from(value == "partial" || (self.tie_on_second && pair.input == "blue")),
            preserved: [("invariant".into(), true)].into(),
        };
        Some(Ballot {
            evaluator: self.evaluator().into(),
            unit: "count".into(),
            a: score(if self.position_bias {
                "complete"
            } else {
                &pair.a
            }),
            b: score(if self.position_bias {
                "partial"
            } else {
                &pair.b
            }),
        })
    }
}
fn req(body: Value) -> Input {
    serde_json::from_value(json!({"api":2,"request":body})).unwrap()
}
fn event(op: &str, id: &str) -> Input {
    req(
        json!({"op":op,"observation":{"event":id,"task":id,"version":1,"kind":"failure","note":"variation","evidence":"event-evidence"}}),
    )
}
fn manual(core: &mut Core, adapter: &Adapter<'_>, key: &str) -> i64 {
    core.run(adapter, event("record", key)).unwrap();
    let proposal = req(json!({"op":"propose","event":key,"proposal":{
        "hypothesis":"observe another position","judgement":judgement("new reasoning")
    }}));
    core.run(adapter, proposal).unwrap()["version"]
        .as_i64()
        .unwrap()
}
fn begin() -> (TempDir, Core) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::create(&dir.path().join("project.db"), &setup()).unwrap();
    (dir, core)
}

#[test]
fn every_path_requires_blinding_and_keeps_mapping_host_only() {
    for automatic in [true, false] {
        let (dir, mut core) = begin();
        let reader = Reader::default();
        let adapter = Adapter::new(&Proposer, &Producer, &reader);
        let result = if automatic {
            core.run(&adapter, event("process", "start")).unwrap()
        } else {
            let id = manual(&mut core, &adapter, "start");
            let activate = req(json!({"op":"activate","candidate":id}));
            assert_eq!(
                core.run(&adapter, activate.clone()).unwrap()["state"],
                "pending"
            );
            assert!(reader.seen.borrow().is_empty());
            let evaluate = req(json!({"op":"evaluate","candidate":id}));
            assert_eq!(
                core.run(&adapter, evaluate.clone()).unwrap()["state"],
                "accept"
            );
            core = Core::open(&dir.path().join("project.db"), &setup().scope).unwrap();
            core.run(&adapter, evaluate).unwrap();
            core.run(&adapter, activate).unwrap()
        };
        assert_eq!(result["state"], "active");
        let report = core.report(2).unwrap().unwrap();
        assert!(report.blind.is_some());
        let seen = reader.seen.borrow();
        assert_eq!(seen.len(), 4);
        for input in ["red", "blue"] {
            let pair: Vec<_> = seen.iter().filter(|p| p.input == input).collect();
            assert_eq!(pair.len(), 2);
            assert_eq!(pair[0].a, pair[1].b);
            assert_eq!(pair[0].b, pair[1].a);
        }
        for op in [
            json!({"op":"resolve"}),
            json!({"op":"history"}),
            json!({"op":"diff","from":1,"to":2}),
            json!({"op":"evaluate","candidate":2}),
            json!({"op":"activate","candidate":2}),
        ] {
            let response = core.run(&adapter, req(op)).unwrap().to_string();
            for secret in [
                "internal-secondary",
                "candidate_is_a",
                "evidence_a",
                "priv-internal",
                "complete",
                "partial",
            ] {
                assert!(!response.contains(secret), "leak: {secret}")
            }
        }
    }
}

#[test]
fn position_bias_and_holdout_ties_cannot_ship() {
    for biased in [true, false] {
        let (_dir, mut core) = begin();
        let reader = Reader {
            position_bias: biased,
            tie_on_second: !biased,
            ..Reader::default()
        };
        let adapter = Adapter::new(&Proposer, &Producer, &reader);
        let response = core.run(&adapter, event("process", "issue")).unwrap();
        assert_eq!(response["state"], if biased { "hold" } else { "reject" });
        core.run(&adapter, req(json!({"op":"activate","candidate":2})))
            .unwrap();
        assert_eq!(
            core.run(&adapter, req(json!({"op":"resolve"}))).unwrap()["version"],
            1
        );
    }
}

#[test]
fn activation_revalidates_the_persisted_trial_after_reopen() {
    for alteration in ["missing", "copied", "ballot", "step"] {
        let (dir, mut core) = begin();
        let reader = Reader::default();
        let adapter = Adapter::new(&Proposer, &Producer, &reader);
        let id = manual(&mut core, &adapter, "first");
        let outcome = core
            .run(&adapter, req(json!({"op":"evaluate","candidate":id})))
            .unwrap();
        assert_eq!(outcome["state"], "accept");
        let path = dir.path().join("project.db");
        let db = Connection::open(&path).unwrap();
        assert!(
            db.execute("UPDATE versions SET report=NULL WHERE version=2", [])
                .is_err()
        );
        assert!(
            db.execute("UPDATE versions SET judgement='{}' WHERE version=2", [])
                .is_err()
        );
        // Simulate a faulty restore outside the API, so the second line of defense is exercised.
        db.execute_batch("DROP TRIGGER freeze_report; DROP TRIGGER freeze_candidate;")
            .unwrap();
        match alteration{
            "missing"=>db.execute("UPDATE versions SET report=NULL WHERE version=2",[]).unwrap(),
            "copied"=>{
                let next=manual(&mut core,&adapter,"second");
                core.run(&adapter,req(json!({"op":"evaluate","candidate":next}))).unwrap();
                db.execute("UPDATE versions SET report=(SELECT report FROM versions WHERE version=?1) WHERE version=2",[next]).unwrap()
            },
            "ballot"=>db.execute("UPDATE versions SET report=json_set(report,'$.report.blind.training.first.a.loss',99) WHERE version=2",[]).unwrap(),
            _=>db.execute("UPDATE versions SET judgement=? WHERE version=2",[serde_json::to_string(&judgement("unreviewed")).unwrap()]).unwrap(),
        };
        drop(core);
        let mut reopened = Core::open(&path, &setup().scope).unwrap();
        assert!(
            reopened
                .run(&adapter, req(json!({"op":"activate","candidate":2})))
                .is_err()
        );
        assert_eq!(
            reopened
                .run(&adapter, req(json!({"op":"resolve"})))
                .unwrap()["version"],
            1
        );
    }
}

#[test]
fn legacy_evidence_is_read_only_and_old_approvals_never_import() {
    for version in [1, 2] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE identity(id INTEGER,scope TEXT,roots TEXT);
            CREATE TABLE observations(seq INTEGER,body TEXT);
            CREATE TABLE versions(version INTEGER,steps TEXT,state TEXT);
            INSERT INTO versions VALUES(2,'[1,2]','accept');",
        )
        .unwrap();
        db.pragma_update(None, "user_version", version).unwrap();
        let mut scope = setup().scope;
        db.execute(
            "INSERT INTO identity VALUES(1,?,?)",
            params![json!(scope).to_string(), roots().to_string()],
        )
        .unwrap();
        let Request::Record { observation } = event("record", "legacy").request else {
            unreachable!()
        };
        db.execute(
            "INSERT INTO observations VALUES(7,?)",
            [json!(observation).to_string()],
        )
        .unwrap();
        drop(db);
        let before = std::fs::read(&path).unwrap();
        assert!(Core::open(&path, &scope).is_err());
        assert_eq!(
            Core::legacy_observations(&path, &scope, 0, 5).unwrap(),
            vec![(7, observation)]
        );
        assert!(
            Core::legacy_observations(&path, &scope, 7, 5)
                .unwrap()
                .is_empty()
        );
        scope.project = "another".into();
        assert!(Core::legacy_observations(&path, &scope, 0, 5).is_err());
        assert_eq!(before, std::fs::read(&path).unwrap());
    }
}

#[test]
fn changing_all_judgement_notes_cannot_edit_the_three_roots_or_mechanical_rules() {
    let expected = json!({
        "version":1,
        "/design-principles":"durable principles that you use to make decisions",
        "/project-goals":"how do you measure success of the overall project and its subsystems?",
        "/empirical-research":"research new asks and ideas against your principles and skills, empirically checked",
        "ja":{
            "/design-principles":"長期的に一貫した判断を行うための原則。",
            "/project-goals":"プロジェクト全体と各機能の成功をどのように測定するか。",
            "/empirical-research":"新しい要求やアイデアを既存の原則・スキルと照合し、実証的な検証によって判断する。"
        }
    });
    let (_dir, mut core) = begin();
    let reader = Reader::default();
    let adapter = Adapter::new(&Proposer, &Producer, &reader);
    let resolve = req(json!({"op":"resolve"}));
    let before = core.run(&adapter, resolve.clone()).unwrap();
    assert_eq!(before["roots"], expected);
    core.run(&adapter, event("record", "notes")).unwrap();
    let notes = json!({"principle":"Protect adjacent content","goal":"Prioritize missing details","research":"Contrast with an independent sample"});
    for field in [
        "min_gain",
        "steps",
        "roots",
        "budget",
        "evaluator",
        "protected",
        "allowed",
        "score",
        "command",
        "mechanics",
    ] {
        let mut injected = notes.clone();
        injected[field] = json!("override");
        assert!(serde_json::from_value::<Judgement>(injected).is_err());
    }
    let request = req(
        json!({"op":"propose","event":"notes","proposal":{"hypothesis":"local evidence","judgement":notes}}),
    );
    let candidate = core.run(&adapter, request).unwrap();
    assert_eq!(candidate["state"], "pending");
    for op in ["evaluate", "activate"] {
        core.run(&adapter, req(json!({"op":op,"candidate":2})))
            .unwrap();
    }
    let after = core.run(&adapter, resolve).unwrap();
    assert_eq!(after["judgement"], notes);
    assert_eq!(after["roots"], expected);
    assert_eq!(after["policy"], before["policy"]);
    assert_eq!(after["revision"], before["revision"]);
    assert_eq!(reader.seen.borrow().len(), 4);
    let diff = core
        .run(&adapter, req(json!({"op":"diff","from":1,"to":2})))
        .unwrap();
    assert_eq!(diff["changes"].as_array().unwrap().len(), 3);
}

#[test]
fn invalid_switch_or_lost_ballots_cannot_be_used_as_skills() {
    for lost in [false, true] {
        let (dir, mut core) = begin();
        let reader = Reader::default();
        let adapter = Adapter::new(&Proposer, &Producer, &reader);
        let id = manual(&mut core, &adapter, "before");
        let path = dir.path().join("project.db");
        let db = Connection::open(&path).unwrap();
        if lost {
            for op in ["evaluate", "activate"] {
                core.run(&adapter, req(json!({"op":op,"candidate":id})))
                    .unwrap();
            }
            let mut stricter = setup().policy;
            stricter.min_gain = 2;
            core.approve_policy(1, &stricter, "new user decision")
                .unwrap();
            let active = core.run(&adapter, req(json!({"op":"resolve"}))).unwrap();
            assert_eq!(active["version"], 2);
            assert_eq!(active["revision"], 2);
            db.execute_batch(
                "DROP TRIGGER freeze_report; UPDATE versions SET report=NULL WHERE version=2;",
            )
            .unwrap();
        } else {
            let bogus =
                "INSERT INTO switches(version,revision,reason) VALUES(2,1,'incomplete restore')";
            assert!(db.execute(bogus, []).is_err());
            db.execute_batch("DROP TRIGGER selected_only;").unwrap();
            db.execute(bogus, []).unwrap();
        }
        for op in [json!({"op":"resolve"}), json!({"op":"begin","task":"new"})] {
            assert!(core.run(&adapter, req(op)).is_err());
        }
    }
}

// Observe real assignment draws without requiring any particular random sequence.
// The invariant under test is that the winning judgement is independent of position.
#[test]
fn random_assignment_preserves_the_decision() {
    let setup = setup();
    let candidate = judgement("new reasoning");
    let mut counts = [0; 4];
    for _ in 0..64 {
        let reader = Reader::default();
        let adapter = Adapter::new(&Proposer, &Producer, &reader);
        let report = engine::compare(&adapter, &setup.policy, &setup.initial, &candidate);
        assert!(engine::verified_acceptance(
            &setup.policy,
            &setup.initial,
            &candidate,
            &report
        ));
        let audit = report.blind.unwrap();
        let i = usize::from(audit.training.candidate_is_a) * 2
            + usize::from(audit.holdout.candidate_is_a);
        counts[i] += 1;
        assert_eq!(reader.seen.borrow().len(), 4);
        assert_eq!(report.training.unwrap().gain, 1);
        assert_eq!(report.holdout.unwrap().gain, 1);
    }
    eprintln!("Candidate positions (BB, BA, AB, AA): {counts:?}");
}
