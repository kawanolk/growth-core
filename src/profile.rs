//! Data-only CLI adapter. Only the trusted host supplies a profile at startup.
//! No model input can populate the independent measurement set.
use anyhow::{Result, ensure};
use growth_core::{
    Adapter, Kind, Measurement, Observation, Proposal, Research, Setup, Steps, engine,
    wire::MAX_INPUT,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs::File, io::Read, path::Path};

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub setup: Setup,
    #[serde(default)]
    rules: Vec<Rule>,
    #[serde(default)]
    measurements: Vec<Sample>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Rule {
    from: Steps,
    kind: Kind,
    proposal: Proposal,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Sample {
    steps: Steps,
    result: Measurement,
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
        let mut seen = HashSet::new();
        for sample in &profile.measurements {
            let result = &sample.result;
            ensure!(
                seen.insert((&sample.steps, &result.case_id)),
                "ambiguous measurement"
            );
            ensure!(
                (1..=64).contains(&sample.steps.len())
                    && sample.steps.iter().all(|op| policy.allowed.contains(op)),
                "invalid measurement steps"
            );
            ensure!(
                result.case_id == policy.training || result.case_id == policy.holdout,
                "unknown case"
            );
        }
        Ok(profile)
    }
}

impl Adapter for Profile {
    fn evaluator(&self) -> &str {
        &self.setup.policy.evaluator
    }

    fn suggest(
        &self,
        current: &[String],
        event: &Observation,
        _: &[Observation],
    ) -> Option<Proposal> {
        self.rules
            .iter()
            .find(|r| r.from == current && r.kind == event.kind)
            .map(|r| r.proposal.clone())
    }

    fn plan(
        &self,
        context: &Research,
        current: &[String],
        event: &Observation,
        _: &[Observation],
    ) -> Option<Proposal> {
        self.rules
            .iter()
            .find(|r| {
                r.from == current
                    && r.kind == event.kind
                    && !context.rejected.contains(&r.proposal.steps)
            })
            .map(|r| r.proposal.clone())
    }

    fn measure(&self, case_id: &str, steps: &[String]) -> Option<Measurement> {
        self.measurements
            .iter()
            .find(|m| m.steps == steps && m.result.case_id == case_id)
            .map(|m| m.result.clone())
    }
}
