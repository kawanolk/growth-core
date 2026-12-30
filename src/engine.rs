//! Stateless checks and comparisons. Only the host can activate a revision.

use crate::{
    Adapter, Artifact, Ballot, BlindPair, Judgement, Observation, Policy, Proposal, Score, Setup,
    check_id, check_text,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const MAX_ITEMS: usize = 64;
const MAX_ARTIFACT_TEXT: usize = 1 << 20;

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

/// These notes have no interpretation as operation IDs or executable commands.
pub fn check_judgement(judgement: &Judgement) -> Result<()> {
    for text in [&judgement.principle, &judgement.goal, &judgement.research] {
        check_text(text, 4096)?;
    }
    Ok(())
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
    ensure!(valid_ids(&policy.allowed), "invalid allowed operations");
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
    check_judgement(&setup.initial)
}

fn check_revision(policy: &Policy, current: &Judgement, proposed: &Judgement) -> Result<()> {
    check_policy(policy)?;
    check_judgement(current)?;
    check_judgement(proposed)?;
    ensure!(current != proposed, "unchanged judgement");
    Ok(())
}

pub fn check_proposal(policy: &Policy, current: &Judgement, proposal: &Proposal) -> Result<()> {
    check_text(&proposal.hypothesis, 4096)?;
    check_revision(policy, current, &proposal.judgement)
}

/// The proposer receives no thresholds or reserved case.
pub fn suggest(
    adapter: &Adapter<'_>,
    policy: &Policy,
    current: &Judgement,
    observation: &Observation,
    recent: &[Observation],
    context: &crate::Research,
) -> Result<Option<Proposal>> {
    let proposal = adapter.planner.plan(context, current, observation, recent);
    if let Some(p) = &proposal {
        check_proposal(policy, current, p)?;
    }
    Ok(proposal)
}

/// This record, including the assignment and all evidence IDs, is host-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub decision: String,
    pub reason: String,
    pub training: Option<Comparison>,
    pub holdout: Option<Comparison>,
    pub blind: Option<BlindAudit>,
}

impl Report {
    pub fn hold(reason: &str) -> Self {
        Self {
            decision: "hold".into(),
            reason: reason.into(),
            training: None,
            holdout: None,
            blind: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub baseline: Score,
    pub candidate: Score,
    pub baseline_evidence: String,
    pub candidate_evidence: String,
    pub gain: i64,
}

/// Bind the ballots to the same policy and pair of judgements used at activation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlindAudit {
    pub policy: Policy,
    pub current: Judgement,
    pub proposed: Judgement,
    pub training: BlindCase,
    pub holdout: BlindCase,
}

/// The assignment and evidence refer to the first presentation. The second
/// presentation uses the same two outputs in the opposite order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlindCase {
    pub case_id: String,
    pub candidate_is_a: bool,
    pub evidence_a: String,
    pub evidence_b: String,
    pub identical_outputs: bool,
    pub first: Ballot,
    pub reversed: Ballot,
}

type Checked<T> = Result<T, &'static str>;

fn check_evidence(ids: [&str; 4]) -> Checked<()> {
    for (i, id) in ids.iter().enumerate() {
        if check_id(id).is_err() {
            return Err("missing_evidence");
        }
        if ids[..i].contains(id) {
            return Err("duplicate_evidence");
        }
    }
    Ok(())
}

fn timed<T>(deadline: Instant, call: impl FnOnce() -> Option<T>) -> Checked<T> {
    if Instant::now() >= deadline {
        return Err("timeout");
    }
    let result = call();
    if Instant::now() >= deadline {
        return Err("timeout");
    }
    result.ok_or("missing_measurement")
}

fn collect(
    adapter: &Adapter<'_>,
    policy: &Policy,
    current: &Judgement,
    proposed: &Judgement,
) -> Checked<BlindAudit> {
    let deadline = Instant::now() + Duration::from_millis(policy.budget.timeout_ms.into());
    check_revision(policy, current, proposed).map_err(|_| "invalid_plan")?;
    if adapter.judge.evaluator() != policy.evaluator {
        return Err("evaluator_mismatch");
    }
    let run = |case_id: &str, judgement: &Judgement| -> Checked<Artifact> {
        let artifact = timed(deadline, || adapter.runner.run(case_id, judgement))?;
        for text in [&artifact.input, &artifact.output] {
            check_text(text, MAX_ARTIFACT_TEXT).map_err(|_| "missing_measurement")?;
        }
        Ok(artifact)
    };

    // Finish all runs before drawing any assignments. Neither producer ever
    // receives a label, a ballot or the order shown to the judge.
    let train_old = run(&policy.training, current)?;
    let train_new = run(&policy.training, proposed)?;
    let test_old = run(&policy.holdout, current)?;
    let test_new = run(&policy.holdout, proposed)?;
    if train_old.input != train_new.input
        || test_old.input != test_new.input
        || train_old.input == test_old.input
    {
        return Err("incomparable_input");
    }
    check_evidence([
        &train_old.evidence,
        &train_new.evidence,
        &test_old.evidence,
        &test_new.evidence,
    ])?;

    let ballot_pair = |case_id: &str, old: Artifact, new: Artifact| -> Checked<BlindCase> {
        let mut random = [0];
        getrandom::fill(&mut random).map_err(|_| "random_unavailable")?;
        let candidate_is_a = random[0] & 1 != 0;
        let (a, b) = if candidate_is_a {
            (new, old)
        } else {
            (old, new)
        };
        let mut pair = BlindPair {
            input: a.input,
            a: a.output,
            b: b.output,
        };
        let first = timed(deadline, || adapter.judge.judge(&pair))?;
        std::mem::swap(&mut pair.a, &mut pair.b);
        let reversed = timed(deadline, || adapter.judge.judge(&pair))?;
        Ok(BlindCase {
            case_id: case_id.into(),
            candidate_is_a,
            evidence_a: a.evidence,
            evidence_b: b.evidence,
            identical_outputs: pair.a == pair.b,
            first,
            reversed,
        })
    };
    Ok(BlindAudit {
        policy: policy.clone(),
        current: current.clone(),
        proposed: proposed.clone(),
        training: ballot_pair(&policy.training, train_old, train_new)?,
        holdout: ballot_pair(&policy.holdout, test_old, test_new)?,
    })
}

impl BlindCase {
    fn unblind(&self, policy: &Policy, case_id: &str) -> Checked<Comparison> {
        for ballot in [&self.first, &self.reversed] {
            if self.case_id != case_id
                || ballot.evaluator != policy.evaluator
                || ballot.unit != policy.unit
            {
                return Err("incomparable_measurement");
            }
            for score in [&ballot.a, &ballot.b] {
                if score.preserved.len() != policy.protected.len()
                    || !policy
                        .protected
                        .iter()
                        .all(|id| score.preserved.contains_key(id))
                {
                    return Err("incomparable_protections");
                }
            }
        }
        if self.first.a != self.reversed.b
            || self.first.b != self.reversed.a
            || (self.identical_outputs && self.first.a != self.first.b)
        {
            return Err("inconsistent_ballot");
        }
        let a = (&self.first.a, &self.evidence_a);
        let b = (&self.first.b, &self.evidence_b);
        let ((baseline, old_id), (candidate, new_id)) =
            if self.candidate_is_a { (b, a) } else { (a, b) };
        Ok(Comparison {
            baseline: baseline.clone(),
            candidate: candidate.clone(),
            baseline_evidence: old_id.clone(),
            candidate_evidence: new_id.clone(),
            gain: i64::from(baseline.loss) - i64::from(candidate.loss),
        })
    }
}

impl BlindAudit {
    fn replay(&self) -> Checked<(Comparison, Comparison)> {
        check_evidence([
            &self.training.evidence_a,
            &self.training.evidence_b,
            &self.holdout.evidence_a,
            &self.holdout.evidence_b,
        ])?;
        Ok((
            self.training.unblind(&self.policy, &self.policy.training)?,
            self.holdout.unblind(&self.policy, &self.policy.holdout)?,
        ))
    }
}

/// Only complete, comparable ballots reach the mechanical acceptance rules.
fn verdict(
    policy: &Policy,
    training: &Comparison,
    holdout: &Comparison,
) -> (&'static str, &'static str) {
    let cases = [training, holdout];
    if cases
        .iter()
        .any(|case| case.candidate.preserved.values().any(|kept| !kept))
    {
        return ("reject", "protection_failed");
    }
    if cases.iter().any(|case| case.gain < 0) {
        return ("reject", "regression");
    }
    if cases
        .iter()
        .any(|case| case.gain < i64::from(policy.min_gain))
    {
        return ("reject", "insufficient_gain");
    }
    if cases
        .iter()
        .any(|case| case.candidate.loss > policy.max_loss)
    {
        return ("reject", "loss_limit_exceeded");
    }
    ("accept", "criteria_met")
}

pub fn compare(
    adapter: &Adapter<'_>,
    policy: &Policy,
    current: &Judgement,
    proposed: &Judgement,
) -> Report {
    let blind = match collect(adapter, policy, current, proposed) {
        Ok(audit) => audit,
        Err(reason) => return Report::hold(reason),
    };
    let mut report = match blind.replay() {
        Ok((training, holdout)) => {
            let (decision, reason) = verdict(policy, &training, &holdout);
            Report {
                decision: decision.into(),
                reason: reason.into(),
                training: Some(training),
                holdout: Some(holdout),
                blind: None,
            }
        }
        Err(reason) => Report::hold(reason),
    };
    report.blind = Some(blind);
    report
}

/// Recompute the decision from persisted votes without invoking any callback.
pub fn verified_acceptance(
    policy: &Policy,
    current: &Judgement,
    proposed: &Judgement,
    report: &Report,
) -> bool {
    let Some(blind) = &report.blind else {
        return false;
    };
    if report.decision != "accept"
        || &blind.policy != policy
        || &blind.current != current
        || &blind.proposed != proposed
        || check_revision(policy, current, proposed).is_err()
    {
        return false;
    }
    blind.replay().is_ok_and(|(training, holdout)| {
        report.training.as_ref() == Some(&training)
            && report.holdout.as_ref() == Some(&holdout)
            && verdict(policy, &training, &holdout)
                == (report.decision.as_str(), report.reason.as_str())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, Judge, Kind, Planner, Research, Runner, Scope};
    use std::cell::RefCell;

    fn judgement(research: &str) -> Judgement {
        Judgement {
            principle: "Preserve structure".into(),
            goal: "Minimize defects".into(),
            research: research.into(),
        }
    }

    fn setup() -> Setup {
        Setup {
            scope: Scope {
                app: "app".into(),
                project: "project".into(),
                skill: "skill".into(),
            },
            principles: vec![],
            initial: judgement("old"),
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
                allowed: vec!["inspect".into()],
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

    struct Fake {
        artifacts: [Option<Artifact>; 4],
        scores: [Score; 4],
        presentations: RefCell<Vec<BlindPair>>,
        change: fn(usize, &mut Option<Ballot>),
    }

    impl Fake {
        fn new() -> Self {
            Self {
                artifacts: std::array::from_fn(|i| {
                    Some(Artifact {
                        input: format!("input-{}", i / 2),
                        output: format!("output-{i}"),
                        evidence: format!("trace-{i}"),
                    })
                }),
                scores: [5, 2, 4, 1].map(|loss| Score {
                    loss,
                    preserved: [("structure".into(), true)].into(),
                }),
                presentations: RefCell::new(vec![]),
                change: |_, _| {},
            }
        }

        fn compare(&self) -> Report {
            let s = setup();
            compare(
                &Adapter::new(self, self, self),
                &s.policy,
                &s.initial,
                &judgement("new"),
            )
        }
    }

    impl Planner for Fake {
        fn plan(
            &self,
            _: &Research,
            _: &Judgement,
            observation: &Observation,
            recent: &[Observation],
        ) -> Option<Proposal> {
            Some(Proposal {
                hypothesis: observation.note.clone(),
                judgement: judgement(&recent.first()?.note),
            })
        }
    }

    impl Runner for Fake {
        fn run(&self, case_id: &str, j: &Judgement) -> Option<Artifact> {
            let row = 2 * usize::from(case_id == "b") + usize::from(j.research == "new");
            self.artifacts[row].clone()
        }
    }

    impl Judge for Fake {
        fn evaluator(&self) -> &str {
            "v1"
        }

        fn judge(&self, pair: &BlindPair) -> Option<Ballot> {
            let score = |output: &str| {
                let i = output.strip_prefix("output-")?.parse::<usize>().ok()?;
                self.scores.get(i).cloned()
            };
            let mut ballot = Some(Ballot {
                evaluator: self.evaluator().into(),
                unit: "count".into(),
                a: score(&pair.a)?,
                b: score(&pair.b)?,
            });
            let mut seen = self.presentations.borrow_mut();
            (self.change)(seen.len(), &mut ballot);
            seen.push(pair.clone());
            ballot
        }
    }

    #[test]
    fn validate_rejects_ambiguous_plans_and_allows_free_local_trials() {
        validate(&setup()).unwrap();
        let invalid: &[fn(&mut Setup)] = &[
            |s| s.scope.project = "x\ny".into(),
            |s| s.policy.holdout = "a".into(),
            |s| s.policy.min_gain = 0,
            |s| s.policy.allowed.push("inspect".into()),
            |s| s.policy.protected.clear(),
            |s| s.initial.principle.clear(),
            |s| s.initial.goal = " ".into(),
            |s| s.initial.research = "x".repeat(4097),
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
        let fake = Fake::new();
        let adapter = Adapter::new(&fake, &fake, &fake);
        let propose = |recent: &[Observation]| {
            suggest(&adapter, &s.policy, &s.initial, &event, recent, &context)
        };
        assert_eq!(propose(&[]).unwrap(), None);
        let mut past = event.clone();
        for invalid in ["old", " ", "text\0"] {
            past.note = invalid.into();
            assert!(propose(std::slice::from_ref(&past)).is_err());
        }
        past.note = "new".into();
        let p = propose(&[past]).unwrap().unwrap();
        assert_eq!(p.hypothesis, event.note);
        assert_eq!(p.judgement, judgement("new"));
    }

    #[test]
    fn both_cases_are_anonymous_mirrored_and_pass_at_exact_thresholds() {
        let fake = Fake::new();
        let report = fake.compare();
        assert_eq!(report.decision, "accept");
        let saved = serde_json::to_string(&report).unwrap();
        assert!(!saved.contains("input-") && !saved.contains("output-"));
        let audit = report.blind.unwrap();
        let seen = fake.presentations.borrow();
        assert_eq!(seen.len(), 4);
        for (i, case, comparison) in [
            (0, audit.training, report.training.unwrap()),
            (2, audit.holdout, report.holdout.unwrap()),
        ] {
            let first = &seen[i];
            let second = &seen[i + 1];
            assert_eq!(first.input, format!("input-{}", i / 2));
            assert_eq!(first.input, second.input);
            assert_eq!(first.a, second.b);
            assert_eq!(first.b, second.a);
            let a = i + usize::from(case.candidate_is_a);
            let b = i + usize::from(!case.candidate_is_a);
            assert_eq!(first.a, format!("output-{a}"));
            assert_eq!(first.b, format!("output-{b}"));
            assert_eq!(case.evidence_a, format!("trace-{a}"));
            assert_eq!(case.evidence_b, format!("trace-{b}"));
            assert_eq!(case.first.a, case.reversed.b);
            assert_eq!(case.first.b, case.reversed.a);
            assert_eq!(comparison.gain, 3);
            assert_eq!(comparison.baseline_evidence, format!("trace-{i}"));
            assert_eq!(comparison.candidate_evidence, format!("trace-{}", i + 1));
        }
    }

    #[test]
    fn invalid_artifacts_never_reach_the_judge() {
        for index in 0..4 {
            let changes: &[fn(&mut Option<Artifact>)] = &[
                |a| *a = None,
                |a| a.as_mut().unwrap().evidence.clear(),
                |a| a.as_mut().unwrap().output.clear(),
                |a| a.as_mut().unwrap().input.push('!'),
            ];
            for change in changes {
                let mut fake = Fake::new();
                change(&mut fake.artifacts[index]);
                assert_eq!(fake.compare().decision, "hold");
                assert!(fake.presentations.borrow().is_empty());
            }
        }
        let mut fake = Fake::new();
        fake.artifacts[3].as_mut().unwrap().evidence = "trace-0".into();
        assert_eq!(fake.compare(), Report::hold("duplicate_evidence"));
        let mut fake = Fake::new();
        for i in [2, 3] {
            fake.artifacts[i].as_mut().unwrap().input = "input-0".into();
        }
        assert_eq!(fake.compare(), Report::hold("incomparable_input"));
    }

    #[test]
    fn missing_or_incomparable_votes_take_priority_over_rejection() {
        let changes: &[fn(&mut Ballot)] = &[
            |b| b.unit = "seconds".into(),
            |b| b.evaluator = "v2".into(),
            |b| b.a.preserved.clear(),
            |b| b.b.preserved = [("other".into(), true)].into(),
            |b| {
                b.b.preserved.insert("extra".into(), true);
            },
            |b| b.a.loss += 1,
        ];
        for i in 0..4 {
            let mut fake = Fake::new();
            fake.scores[1].loss = 6;
            let report = fake.compare();
            assert_eq!(report.decision, "reject");
            for change in changes {
                let mut blind = report.blind.clone().unwrap();
                let vote = match i {
                    0 => &mut blind.training.first,
                    1 => &mut blind.training.reversed,
                    2 => &mut blind.holdout.first,
                    _ => &mut blind.holdout.reversed,
                };
                change(vote);
                assert!(blind.replay().is_err());
            }
        }
        let mut fake = Fake::new();
        fake.scores[1].loss = 6;
        fake.change = |i, vote| {
            if i == 3 {
                *vote = None
            }
        };
        assert_eq!(fake.compare(), Report::hold("missing_measurement"));
    }

    #[test]
    fn position_bias_and_different_scores_for_identical_outputs_are_held() {
        let mut fake = Fake::new();
        fake.change = |_, vote| {
            let vote = vote.as_mut().unwrap();
            vote.a.loss = 1;
            vote.b.loss = 5;
        };
        let held = fake.compare();
        assert_eq!(held.decision, "hold");
        assert_eq!(held.reason, "inconsistent_ballot");
        assert!(held.blind.is_some());
        assert_eq!(fake.presentations.borrow().len(), 4);

        let mut fake = Fake::new();
        fake.artifacts[1].as_mut().unwrap().output = "output-0".into();
        assert_eq!(fake.compare().reason, "insufficient_gain");
        fake.presentations.borrow_mut().clear();
        fake.change = |i, vote| {
            let vote = vote.as_mut().unwrap();
            match i {
                0 => vote.a.loss = 1,
                1 => vote.b.loss = 1,
                _ => {}
            }
        };
        assert_eq!(fake.compare().reason, "inconsistent_ballot");
    }

    #[test]
    fn a_tie_regression_small_gain_excess_loss_or_damage_on_either_case_rejects() {
        for i in [0, 2] {
            let mut fake = Fake::new();
            for (old, new, reason) in [
                (1, 1, "insufficient_gain"),
                (4, 2, "insufficient_gain"),
                (1, u32::MAX, "regression"),
                (7, 3, "loss_limit_exceeded"),
            ] {
                fake.scores[i].loss = old;
                fake.scores[i + 1].loss = new;
                let report = fake.compare();
                assert_eq!(report.decision, "reject");
                assert_eq!(report.reason, reason);
                let case = if i == 0 {
                    report.training
                } else {
                    report.holdout
                };
                assert_eq!(case.unwrap().gain, i64::from(old) - i64::from(new));
            }
            let mut fake = Fake::new();
            fake.scores[i + 1]
                .preserved
                .insert("structure".into(), false);
            assert_eq!(fake.compare().reason, "protection_failed");
        }
    }

    #[test]
    fn stored_acceptance_requires_the_original_policy_pair_ballots_and_result() {
        let s = setup();
        let proposed = judgement("new");
        let verify = |r: &Report| verified_acceptance(&s.policy, &s.initial, &proposed, r);
        let saved = serde_json::to_string(&Fake::new().compare()).unwrap();
        let report: Report = serde_json::from_str(&saved).unwrap();
        assert!(verify(&report));
        let changes: &[fn(&mut Report)] = &[
            |r| r.decision = "hold".into(),
            |r| r.reason.clear(),
            |r| r.training.as_mut().unwrap().gain += 1,
            |r| r.holdout = None,
            |r| r.blind = None,
            |r| r.blind.as_mut().unwrap().current.research.push('!'),
            |r| r.blind.as_mut().unwrap().proposed.goal.push('!'),
            |r| r.blind.as_mut().unwrap().policy.max_loss += 1,
            |r| r.blind.as_mut().unwrap().training.candidate_is_a ^= true,
            |r| r.blind.as_mut().unwrap().training.evidence_a.push('!'),
            |r| r.blind.as_mut().unwrap().holdout.case_id = "a".into(),
            |r| r.blind.as_mut().unwrap().holdout.reversed.a.loss += 1,
        ];
        for change in changes {
            let mut altered = report.clone();
            change(&mut altered);
            assert!(!verify(&altered));
        }

        let mut fake = Fake::new();
        fake.scores[2].loss = 1;
        let mut rejected = fake.compare();
        rejected.decision = "accept".into();
        rejected.reason = "criteria_met".into();
        assert!(!verify(&rejected));
    }
}
