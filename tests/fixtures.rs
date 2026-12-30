mod support;

use growth_core::{Adapter, Kind, Observation};
use support::fixture;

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
        let (setup, adapter) = fixture(name, "local").unwrap();
        let policy = setup.policy;
        assert_eq!(setup.scope.app, name);
        assert_eq!(setup.scope.project, "local");
        assert_eq!(adapter.evaluator(), policy.evaluator);
        assert_eq!(setup.initial, ["baseline"]);
        let proposal = adapter.suggest(&setup.initial, &failure(), &[]).unwrap();
        assert_eq!(proposal.steps, ["baseline", "repair"]);
        assert!(!proposal.hypothesis.is_empty());
        assert!(adapter.suggest(&proposal.steps, &failure(), &[]).is_none());

        for (case, expected) in [(&policy.training, losses[0]), (&policy.holdout, losses[1])] {
            let original = adapter.measure(case, &setup.initial).unwrap();
            let repaired = adapter.measure(case, &proposal.steps).unwrap();
            let unchanged = adapter
                .measure(case, &["baseline".into(), "noop".into()])
                .unwrap();
            assert_eq!(original.loss, expected);
            assert_eq!(unchanged.loss, expected);
            assert_eq!(repaired.loss, 0);
            assert_ne!(original.evidence, repaired.evidence);
            for result in [original, unchanged, repaired] {
                assert_eq!(&result.case_id, case);
                assert_eq!(result.evaluator, policy.evaluator);
                assert_eq!(result.unit, unit);
                assert!(!result.evidence.is_empty());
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
        let (setup, adapter) = fixture(name, "local").unwrap();
        for case in [setup.policy.training, setup.policy.holdout] {
            let mut steps = vec!["baseline".into(), "overcorrect".into()];
            let result = adapter.measure(&case, &steps).unwrap();
            assert_eq!(result.loss, 0);
            assert_eq!(result.preserved.len(), keys.len());
            assert!(keys.iter().all(|key| !result.preserved[*key]));
            steps.push("repair".into());
            assert_eq!(
                adapter.measure(&case, &steps).unwrap().preserved,
                result.preserved
            );
        }
    }
}

#[test]
fn measurements_replay_and_reject_unrelated_cases_or_invalid_operations() {
    let (setup, hair) = fixture("hair", "local").unwrap();
    let (_, documents) = fixture("document", "local").unwrap();
    let (_, reopened) = fixture("hair", "local").unwrap();
    let case = &setup.policy.training;
    let original = hair.measure(case, &setup.initial).unwrap();
    assert_eq!(reopened.measure(case, &setup.initial).unwrap(), original);
    assert!(documents.measure(case, &setup.initial).is_none());
    assert!(fixture("unknown", "local").is_err());
    for steps in [
        vec![],
        vec!["repair".into()],
        vec!["baseline".into(), "baseline".into()],
        vec!["baseline".into(), "change-threshold".into()],
    ] {
        assert!(hair.measure(case, &steps).is_none());
    }
    let mut success = failure();
    success.kind = Kind::Success;
    assert!(hair.suggest(&setup.initial, &success, &[]).is_none());
}
