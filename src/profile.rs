//! Data-only CLI host. Separate the proposal rules, recorded outputs and private
//! reference values before handing the three roles to the core.
use anyhow::{Result, ensure};
use growth_core::{
    Artifact, Ballot, BlindPair, Judge, Judgement, Kind, Observation, Planner, Proposal, Research,
    Runner, Score, Setup, engine, wire::MAX_INPUT,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::Read,
    path::Path,
};

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub setup: Setup,
    #[serde(default)]
    rules: Vec<Rule>,
    cases: Vec<Case>,
    #[serde(default)]
    outputs: Vec<Output>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Rule {
    from: Judgement,
    kind: Kind,
    proposal: Proposal,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Case {
    case_id: String,
    input: String,
    reference: Record,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Output {
    case_id: String,
    judgement: Judgement,
    output: Record,
    evidence: String,
}

/// Ordered values and the actual contents of each protected field.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Record {
    values: Vec<String>,
    protected: BTreeMap<String, String>,
}

impl Profile {
    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_INPUT as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_INPUT, "profile too large");
        let profile: Self = serde_json::from_slice(&bytes)?;
        engine::validate(&profile.setup)?;
        let policy = &profile.setup.policy;
        for rule in &profile.rules {
            engine::check_proposal(policy, &rule.from, &rule.proposal)?;
        }
        let mut cases = HashSet::new();
        let mut inputs = HashSet::new();
        for case in &profile.cases {
            ensure!(cases.insert(&case.case_id), "duplicate case");
            ensure!(
                !case.input.trim().is_empty()
                    && !case.input.contains('\0')
                    && inputs.insert(&case.input),
                "invalid or repeated input"
            );
            let fields = &case.reference.protected;
            ensure!(
                fields.len() == policy.protected.len()
                    && policy.protected.iter().all(|id| fields.contains_key(id)),
                "invalid reference fields"
            );
        }
        ensure!(
            cases == HashSet::from([&policy.training, &policy.holdout]),
            "expected training and holdout cases"
        );
        let mut seen = HashSet::new();
        let mut evidence = HashSet::new();
        for run in &profile.outputs {
            let j = &run.judgement;
            engine::check_judgement(j)?;
            ensure!(cases.contains(&run.case_id), "unknown case");
            ensure!(
                seen.insert((&run.case_id, &j.principle, &j.goal, &j.research)),
                "ambiguous output"
            );
            ensure!(evidence.insert(&run.evidence), "repeated evidence");
        }
        Ok(profile)
    }

    pub fn components(&self) -> (impl Planner + '_, impl Runner + '_, impl Judge + '_) {
        let runner = Replay {
            inputs: self
                .cases
                .iter()
                .map(|c| (c.case_id.as_str(), c.input.as_str()))
                .collect(),
            outputs: &self.outputs,
        };
        let judge = ReferenceJudge {
            evaluator: &self.setup.policy.evaluator,
            unit: &self.setup.policy.unit,
            references: self
                .cases
                .iter()
                .map(|c| (c.input.as_str(), &c.reference))
                .collect(),
        };
        (Rules(&self.rules), runner, judge)
    }
}

struct Rules<'a>(&'a [Rule]);

impl Planner for Rules<'_> {
    fn plan(
        &self,
        context: &Research,
        current: &Judgement,
        event: &Observation,
        _: &[Observation],
    ) -> Option<Proposal> {
        self.0
            .iter()
            .find(|r| {
                r.from == *current
                    && r.kind == event.kind
                    && !context.rejected.contains(&r.proposal.judgement)
            })
            .map(|r| r.proposal.clone())
    }
}

struct Replay<'a> {
    inputs: BTreeMap<&'a str, &'a str>,
    outputs: &'a [Output],
}

impl Runner for Replay<'_> {
    fn run(&self, case_id: &str, judgement: &Judgement) -> Option<Artifact> {
        let run = self
            .outputs
            .iter()
            .find(|r| r.case_id == case_id && r.judgement == *judgement)?;
        Some(Artifact {
            input: self.inputs.get(case_id)?.to_string(),
            output: serde_json::to_string(&run.output).ok()?,
            evidence: run.evidence.clone(),
        })
    }
}

struct ReferenceJudge<'a> {
    evaluator: &'a str,
    unit: &'a str,
    references: BTreeMap<&'a str, &'a Record>,
}

impl Judge for ReferenceJudge<'_> {
    fn evaluator(&self) -> &str {
        self.evaluator
    }

    fn judge(&self, pair: &BlindPair) -> Option<Ballot> {
        let reference = self.references.get(pair.input.as_str())?;
        Some(Ballot {
            evaluator: self.evaluator.to_owned(),
            unit: self.unit.to_owned(),
            a: reference.score(&pair.a)?,
            b: reference.score(&pair.b)?,
        })
    }
}

impl Record {
    fn score(&self, output: &str) -> Option<Score> {
        let actual: Self = serde_json::from_str(output).ok()?;
        if !self.protected.keys().eq(actual.protected.keys()) {
            return None;
        }
        let mismatches = self
            .values
            .iter()
            .zip(&actual.values)
            .filter(|(a, b)| a != b)
            .count();
        let length_gap = self.values.len().abs_diff(actual.values.len());
        Some(Score {
            loss: (mismatches + length_gap).try_into().ok()?,
            preserved: self
                .protected
                .iter()
                .map(|(id, value)| (id.clone(), actual.protected[id] == *value))
                .collect(),
        })
    }
}
