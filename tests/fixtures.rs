mod support;

use growth_core::{Adapter, Artifact, Ballot, BlindPair, Kind, Observation, Research, Setup};
use support::{BROAD, LATE, LOCAL, UNCHANGED, fixture, revised};

fn context(setup: &Setup) -> Research {
    let p = &setup.policy;
    Research {
        roots: growth_core::roots(),
        principles: setup.principles.clone(),
        goal: p.goal.clone(),
        objective: p.objective.clone(),
        constraints: p.constraints.clone(),
        allowed: p.allowed.clone(),
        protected: p.protected.clone(),
        metric: p.metric.clone(),
        rejected: vec![],
    }
}

fn review(adapter: &Adapter<'_>, left: &Artifact, right: &Artifact) -> Ballot {
    assert_eq!(left.input, right.input);
    assert_ne!(left.evidence, right.evidence);
    let mut pair = BlindPair {
        input: left.input.clone(),
        a: left.output.clone(),
        b: right.output.clone(),
    };
    let result = adapter.judge.judge(&pair).unwrap();
    std::mem::swap(&mut pair.a, &mut pair.b);
    let reverse = adapter.judge.judge(&pair).unwrap();
    assert_eq!(result.a, reverse.b);
    assert_eq!(result.b, reverse.a);
    result
}

fn failure() -> Observation {
    Observation {
        event: "issue-1".into(),
        task: "first".into(),
        version: 1,
        kind: Kind::Failure,
        note: "User noticed an omission".into(),
        evidence: Some("example-1".into()),
        value: None,
        unit: None,
        corrects: None,
    }
}

#[test]
fn local_repairs_cover_both_inputs_and_preserve_protected_features() {
    // Three visible scalp sites in the low tie project to 2 + 3 + 2 pixels.
    // A second character's wider 7x5 head and higher tie expose two rows
    // of 2 + 3 + 3 pixels each, compared with the first character's 5x4 head.
    for (name, unit, losses) in [("hair", "gaps", [7, 16]), ("document", "headings", [1, 3])] {
        let (setup, app) = fixture(name, "local").unwrap();
        let adapter = app.adapter();
        let policy = &setup.policy;
        assert_eq!(setup.scope.app, name);
        assert_eq!(setup.scope.project, "local");
        assert_eq!(adapter.judge.evaluator(), policy.evaluator);
        let ctx = context(&setup);
        let proposal = adapter
            .planner
            .plan(&ctx, &setup.initial, &failure(), &[])
            .unwrap();
        assert_eq!(proposal.judgement, revised(&setup.initial, LOCAL));
        assert!(!proposal.hypothesis.is_empty());
        assert!(
            adapter
                .planner
                .plan(&ctx, &proposal.judgement, &failure(), &[])
                .is_none()
        );

        for (case, expected) in [(&policy.training, losses[0]), (&policy.holdout, losses[1])] {
            let original = adapter.runner.run(case, &setup.initial).unwrap();
            let repaired = adapter.runner.run(case, &proposal.judgement).unwrap();
            let unchanged = adapter
                .runner
                .run(case, &revised(&setup.initial, UNCHANGED))
                .unwrap();
            assert_eq!(original.output, unchanged.output);
            for artifact in [&original, &repaired, &unchanged] {
                assert!(!artifact.evidence.is_empty());
                for private in [
                    case,
                    &artifact.evidence,
                    &proposal.hypothesis,
                    &proposal.judgement.research,
                ] {
                    assert!(!artifact.input.contains(private));
                    assert!(!artifact.output.contains(private));
                }
            }
            let ballot = review(&adapter, &original, &repaired);
            let repeat = review(&adapter, &original, &unchanged);
            assert_eq!(ballot.evaluator, policy.evaluator);
            assert_eq!(ballot.unit, unit);
            assert_eq!(ballot.a.loss, expected);
            assert_eq!(ballot.b.loss, 0);
            assert_eq!(repeat.a, ballot.a);
            assert_eq!(repeat.a, repeat.b);
            for result in [ballot.a, ballot.b, repeat.b] {
                assert_eq!(result.preserved.len(), policy.protected.len());
                assert!(policy.protected.iter().all(|id| result.preserved[id]));
            }
        }
    }
}

#[test]
fn eliminating_loss_can_still_damage_the_original() {
    for (name, keys) in [
        ("hair", &["silhouette", "fringe", "part"][..]),
        ("document", &["tables"][..]),
    ] {
        let (setup, app) = fixture(name, "local").unwrap();
        let adapter = app.adapter();
        for case in [setup.policy.training, setup.policy.holdout] {
            let render = |note| {
                adapter
                    .runner
                    .run(&case, &revised(&setup.initial, note))
                    .unwrap()
            };
            let result = review(&adapter, &render(BROAD), &render(LATE));
            assert_eq!(result.a.loss, 0);
            assert_eq!(result.a.preserved.len(), keys.len());
            assert!(keys.iter().all(|key| !result.a.preserved[*key]));
            assert_eq!(result.a, result.b);
        }
    }
}

#[test]
fn artifacts_replay_and_reject_unrelated_cases_or_unsupported_notes() {
    let (setup, hair) = fixture("hair", "local").unwrap();
    let (_, documents) = fixture("document", "local").unwrap();
    let (_, reopened) = fixture("hair", "local").unwrap();
    let case = &setup.policy.training;
    let adapter = hair.adapter();
    let original = adapter.runner.run(case, &setup.initial).unwrap();
    assert_eq!(
        reopened.adapter().runner.run(case, &setup.initial).unwrap(),
        original
    );
    assert!(
        documents
            .adapter()
            .runner
            .run(case, &setup.initial)
            .is_none()
    );
    assert!(fixture("unknown", "local").is_err());
    for invalid in ["", "repair", "baseline", "change-threshold"] {
        assert!(
            adapter
                .runner
                .run(case, &revised(&setup.initial, invalid))
                .is_none()
        );
    }
    let malformed = BlindPair {
        input: original.input,
        a: original.output,
        b: "invalid".into(),
    };
    assert!(adapter.judge.judge(&malformed).is_none());
    let mut success = failure();
    success.kind = Kind::Success;
    assert!(
        adapter
            .planner
            .plan(&context(&setup), &setup.initial, &success, &[])
            .is_none()
    );
}
