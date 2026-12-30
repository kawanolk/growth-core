//! Stateless checks and comparisons. Only the host can activate a revision.

use crate::{Adapter, Measurement, Observation, Policy, Proposal, Setup, check_id, check_text};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const MAX_ITEMS: usize = 64;

fn valid_ids(ids: &[String]) -> bool {
    (1..=MAX_ITEMS).contains(&ids.len())
        && ids
            .iter()
            .enumerate()
            .all(|(i, id)| check_id(id).is_ok() && !ids[..i].contains(id))
}

fn check_texts(items: &[String]) -> Result<()> {
    ensure!(items.len() <= MAX_ITEMS, "too many entries");
    items.iter().try_for_each(|text| check_text(text, 4096))
}

fn valid_steps(policy: &Policy, steps: &[String]) -> bool {
    (1..=MAX_ITEMS).contains(&steps.len()) && steps.iter().all(|step| policy.allowed.contains(step))
}

fn check_policy(policy: &Policy) -> Result<()> {
    check_text(&policy.goal, 4096)?;
    check_text(&policy.objective, 4096)?;
    check_texts(&policy.constraints)?;
    for id in [
        &policy.metric,
        &policy.unit,
        &policy.evaluator,
        &policy.training,
        &policy.holdout,
    ] {
        check_id(id)?;
    }
    ensure!(policy.training != policy.holdout, "cases must be distinct");
    ensure!(policy.min_gain > 0, "expected a positive minimum gain");
    ensure!(valid_ids(&policy.protected), "invalid protection list");
    ensure!(valid_ids(&policy.allowed), "invalid allowed steps");
    let budget = &policy.budget;
    ensure!((1..=10_000).contains(&budget.trials), "invalid trial limit");
    ensure!(
        (1..=3_600_000).contains(&budget.timeout_ms),
        "invalid time limit"
    );
    ensure!(budget.memory_kib > 0, "invalid memory limit");
    Ok(())
}

pub fn validate(setup: &Setup) -> Result<()> {
    let scope = &setup.scope;
    for id in [&scope.app, &scope.project, &scope.skill] {
        check_id(id)?;
    }
    check_texts(&setup.principles)?;
    check_policy(&setup.policy)?;
    ensure!(
        valid_steps(&setup.policy, &setup.initial),
        "invalid initial steps"
    );
    Ok(())
}

fn valid_revision(policy: &Policy, current: &[String], proposed: &[String]) -> bool {
    current != proposed && valid_steps(policy, current) && valid_steps(policy, proposed)
}

pub fn check_proposal(policy: &Policy, current: &[String], proposal: &Proposal) -> Result<()> {
    check_policy(policy)?;
    check_text(&proposal.hypothesis, 4096)?;
    ensure!(
        valid_revision(policy, current, &proposal.steps),
        "invalid or unchanged steps"
    );
    Ok(())
}

/// The proposer receives no thresholds or reserved case.
pub fn suggest(
    adapter: &dyn Adapter,
    policy: &Policy,
    current: &[String],
    observation: &Observation,
    recent: &[Observation],
    context: &crate::Research,
) -> Result<Option<Proposal>> {
    let proposal = adapter.plan(context, current, observation, recent);
    if let Some(p) = &proposal {
        check_proposal(policy, current, p)?;
    }
    Ok(proposal)
}

/// The complete audit record is private to the host, including case IDs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub decision: String,
    pub reason: String,
    pub training: Option<Comparison>,
    pub holdout: Option<Comparison>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comparison {
    pub baseline: Measurement,
    pub candidate: Measurement,
    pub gain: i64,
}

/// Loss is minimized. A negative gain therefore indicates a regression.
fn verdict(
    policy: &Policy,
    training: &Comparison,
    holdout: &Comparison,
) -> (&'static str, &'static str) {
    for case in [training, holdout] {
        if case.candidate.preserved.values().any(|kept| !kept) {
            return ("reject", "protection_failed");
        }
    }
    if training.gain < i64::from(policy.min_gain) {
        return ("reject", "insufficient_gain");
    }
    if holdout.gain < 0 {
        return ("reject", "regression");
    }
    if training.candidate.loss > policy.max_loss || holdout.candidate.loss > policy.max_loss {
        return ("reject", "loss_limit_exceeded");
    }
    ("accept", "criteria_met")
}

pub fn compare(
    adapter: &dyn Adapter,
    policy: &Policy,
    current: &[String],
    proposed: &[String],
) -> Report {
    let started = Instant::now();
    let timeout = Duration::from_millis(u64::from(policy.budget.timeout_ms));
    let measure = |case_id: &str, steps: &[String]| {
        if started.elapsed() >= timeout {
            return Err("timeout");
        }
        let output = adapter.measure(case_id, steps);
        if started.elapsed() >= timeout {
            return Err("timeout");
        }
        let result = output.ok_or("missing_measurement")?;
        if result.case_id != case_id
            || result.evaluator != policy.evaluator
            || result.unit != policy.unit
        {
            return Err("incomparable_measurement");
        }
        if check_id(&result.evidence).is_err() {
            return Err("missing_evidence");
        }
        if result.preserved.len() != policy.protected.len()
            || !policy
                .protected
                .iter()
                .all(|id| result.preserved.contains_key(id))
        {
            return Err("incomparable_protections");
        }
        Ok(result)
    };
    let pair = |case_id: &str| -> Result<Comparison, &'static str> {
        let baseline = measure(case_id, current)?;
        let candidate = measure(case_id, proposed)?;
        let gain = i64::from(baseline.loss) - i64::from(candidate.loss);
        Ok(Comparison {
            baseline,
            candidate,
            gain,
        })
    };
    let mut training = None;
    let mut holdout = None;
    let mut assess = || -> Result<_, &'static str> {
        if check_policy(policy).is_err() || !valid_revision(policy, current, proposed) {
            return Err("invalid_plan");
        }
        if adapter.evaluator() != policy.evaluator {
            return Err("evaluator_mismatch");
        }
        // A missing or incomparable measurement takes priority over a rejection.
        let primary = training.insert(pair(&policy.training)?);
        let confirmation = holdout.insert(pair(&policy.holdout)?);
        Ok(verdict(policy, primary, confirmation))
    };
    let (decision, reason) = assess().unwrap_or_else(|reason| ("hold", reason));
    Report {
        decision: decision.into(),
        reason: reason.into(),
        training,
        holdout,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, Kind, Scope};

    fn setup() -> Setup {
        Setup {
            scope: Scope {
                app: "app".into(),
                project: "project".into(),
                skill: "skill".into(),
            },
            principles: vec![],
            initial: vec!["old".into()],
            policy: Policy {
                goal: "Preserve structure".into(),
                objective: "Minimize defects".into(),
                constraints: vec![],
                metric: "defects".into(),
                unit: "count".into(),
                max_loss: 2,
                min_gain: 3,
                protected: vec!["structure".into()],
                evaluator: "v1".into(),
                training: "a".into(),
                holdout: "b".into(),
                allowed: vec!["old".into(), "new".into()],
                budget: Budget {
                    trials: 1,
                    timeout_ms: 1000,
                    memory_kib: 1024,
                    tokens: 0,
                    micro_usd: 0,
                },
            },
        }
    }

    struct Fake([Option<Measurement>; 4]);

    impl Fake {
        fn new() -> Self {
            Self([("a", 5), ("a", 2), ("b", 1), ("b", 1)].map(|(id, loss)| {
                Some(Measurement {
                    case_id: id.into(),
                    evaluator: "v1".into(),
                    unit: "count".into(),
                    loss,
                    preserved: [("structure".into(), true)].into(),
                    evidence: format!("e-{id}-{loss}"),
                })
            }))
        }

        fn run(&self) -> Report {
            let s = setup();
            compare(self, &s.policy, &s.initial, &["new".into()])
        }
    }

    impl Adapter for Fake {
        fn evaluator(&self) -> &str {
            "v1"
        }

        fn suggest(
            &self,
            _: &[String],
            observation: &Observation,
            recent: &[Observation],
        ) -> Option<Proposal> {
            Some(Proposal {
                hypothesis: observation.note.clone(),
                steps: vec![recent.first()?.note.clone()],
            })
        }

        fn measure(&self, case_id: &str, steps: &[String]) -> Option<Measurement> {
            let row = 2 * usize::from(case_id == "b") + usize::from(steps[0] == "new");
            self.0[row].clone()
        }
    }

    #[test]
    fn validate_rejects_ambiguous_plans_and_allows_free_local_trials() {
        validate(&setup()).unwrap();
        let invalid: &[fn(&mut Setup)] = &[
            |s| s.scope.project = "x\ny".into(),
            |s| s.policy.holdout = "a".into(),
            |s| s.policy.min_gain = 0,
            |s| s.policy.allowed.push("old".into()),
            |s| s.policy.protected.clear(),
            |s| s.initial = vec!["unknown".into()],
            |s| s.policy.budget.trials = 10_001,
            |s| s.policy.budget.timeout_ms = 0,
            |s| s.policy.budget.memory_kib = 0,
            |s| s.principles = vec!["rule".into(); MAX_ITEMS + 1],
        ];
        for change in invalid {
            let mut s = setup();
            change(&mut s);
            assert!(validate(&s).is_err());
        }
    }

    #[test]
    fn generated_proposals_follow_the_same_rules_as_manual_ones() {
        let s = setup();
        let event = Observation {
            event: "event".into(),
            task: "task".into(),
            version: 1,
            kind: Kind::Failure,
            note: "try a replacement".into(),
            evidence: None,
            value: None,
            unit: None,
            corrects: None,
        };
        let context = crate::Research::new(&s.policy, vec![], vec![]);
        let propose = |recent: &[Observation]| {
            suggest(
                &Fake::new(),
                &s.policy,
                &s.initial,
                &event,
                recent,
                &context,
            )
        };
        assert_eq!(propose(&[]).unwrap(), None);
        let mut past = event.clone();
        for invalid in ["old", "remove_protections"] {
            past.note = invalid.into();
            assert!(propose(std::slice::from_ref(&past)).is_err());
        }
        past.note = "new".into();
        let p = propose(&[past]).unwrap().unwrap();
        assert_eq!(p.hypothesis, event.note);
        assert_eq!(p.steps, ["new"]);
    }

    #[test]
    fn exact_thresholds_and_a_stable_holdout_pass() {
        let report = Fake::new().run();
        assert_eq!(report.decision, "accept");
        assert_eq!(report.training.unwrap().gain, 3);
        assert_eq!(report.holdout.unwrap().gain, 0);
    }

    #[test]
    fn any_incomplete_or_mismatched_result_blocks_acceptance() {
        let changes: &[fn(&mut Measurement)] = &[
            |m| m.unit = "seconds".into(),
            |m| m.case_id = "other".into(),
            |m| m.evaluator = "v2".into(),
            |m| m.evidence = " ".into(),
            |m| m.preserved.clear(),
            |m| m.preserved = [("other".into(), true)].into(),
        ];
        for index in 0..4 {
            let mut missing = Fake::new();
            missing.0[index] = None;
            assert_eq!(missing.run().decision, "hold");
            for change in changes {
                let mut fake = Fake::new();
                change(fake.0[index].as_mut().unwrap());
                assert_eq!(fake.run().decision, "hold");
            }
        }
    }

    #[test]
    fn reject_regression_insufficient_gain_excess_loss_and_damage() {
        let mut fake = Fake::new();
        fake.0[3].as_mut().unwrap().loss = u32::MAX;
        let report = fake.run();
        assert_eq!(report.decision, "reject");
        assert_eq!(report.reason, "regression");
        assert_eq!(report.holdout.unwrap().gain, 1 - i64::from(u32::MAX));
        let mut fake = Fake::new();
        fake.0[0].as_mut().unwrap().loss = 4;
        assert_eq!(fake.run().reason, "insufficient_gain");
        fake.0[0].as_mut().unwrap().loss = 7;
        fake.0[1].as_mut().unwrap().loss = 3;
        assert_eq!(fake.run().reason, "loss_limit_exceeded");
        for index in [1, 3] {
            let mut fake = Fake::new();
            fake.0[index]
                .as_mut()
                .unwrap()
                .preserved
                .insert("structure".into(), false);
            assert_eq!(fake.run().reason, "protection_failed");
        }
    }
}
