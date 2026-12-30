use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

macro_rules! data {
    ($($item:item)*) => {$(
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        $item
    )*};
}

data! {
    pub struct Scope { pub app: String, pub project: String, pub skill: String }
    pub struct Budget {
        pub trials: u32, pub timeout_ms: u32, pub memory_kib: u32, pub tokens: u32, pub micro_usd: u32,
    }
    pub struct Policy {
        pub goal: String, pub objective: String, pub constraints: Vec<String>,
        pub metric: String, pub unit: String, pub max_loss: u32, pub min_gain: u32,
        pub protected: Vec<String>, pub evaluator: String, pub training: String, pub holdout: String,
        pub allowed: Vec<String>, pub budget: Budget,
    }
    /// L2 interprets L0/L1. These are inert judgement notes, never executable instructions.
    pub struct Judgement {
        pub principle: String,
        pub goal: String,
        pub research: String,
    }
    pub struct Setup {
        pub scope: Scope, pub policy: Policy,
        pub principles: Vec<String>, pub initial: Judgement,
    }
    pub struct Proposal { pub hypothesis: String, pub judgement: Judgement }
    pub struct Observation {
        pub event: String, pub task: String, pub version: i64,
        pub kind: Kind, pub note: String, pub evidence: Option<String>,
        pub value: Option<i64>, pub unit: Option<String>, pub corrects: Option<String>,
    }
    #[serde(rename_all="snake_case")]
    pub enum Kind { Request, Success, Failure, Feedback, Counterexample, Measurement, GoalSuggestion, Correction }
    #[serde(tag="op", rename_all="snake_case")]
    pub enum Request {
        Resolve { query: Option<String>, limit: Option<u8> },
        Record { observation: Observation },
        Process { observation: Observation },
        Propose { event: String, proposal: Proposal },
        Evaluate { candidate: i64 },
        Activate { candidate: i64 },
        Evolve { event: String },
        Diff { from: i64, to: i64 },
        History { before: Option<i64>, limit: Option<u8> },
        Begin { task: String },
    }
    pub struct Input { pub api: u8, pub request: Request }
    /// The host supplies a common, anonymized task and one result per run.
    pub struct Artifact { pub input: String, pub output: String, pub evidence: String }
    /// This is the entire evaluation payload. No version, case ID, plan, evidence ID or threshold.
    pub struct BlindPair { pub input: String, pub a: String, pub b: String }
    pub struct Score { pub loss: u32, pub preserved: std::collections::BTreeMap<String,bool> }
    pub struct Ballot { pub evaluator: String, pub unit: String, pub a: Score, pub b: Score }
}

/// A reservation covers one suggestion, four runs and four blind ballots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Estimate {
    pub memory_kib: u32,
    pub tokens: u32,
    pub micro_usd: u32,
}

#[derive(Debug, Serialize)]
pub struct Research {
    pub roots: serde_json::Value,
    pub principles: Vec<String>,
    pub goal: String,
    pub objective: String,
    pub constraints: Vec<String>,
    pub allowed: Vec<String>,
    pub protected: Vec<String>,
    pub metric: String,
    pub rejected: Vec<Judgement>,
}

pub trait Planner {
    fn plan(
        &self,
        context: &Research,
        current: &Judgement,
        observation: &Observation,
        recent: &[Observation],
    ) -> Option<Proposal>;
}
pub trait Runner {
    fn run(&self, case_id: &str, judgement: &Judgement) -> Option<Artifact>;
}
pub trait Judge {
    fn evaluator(&self) -> &str;
    fn judge(&self, pair: &BlindPair) -> Option<Ballot>;
}

/// Host-only wiring. Keep judge implementations independent of planner and runner.
pub struct Adapter<'a> {
    pub planner: &'a dyn Planner,
    pub runner: &'a dyn Runner,
    pub judge: &'a dyn Judge,
    pub estimate: Estimate,
}
impl<'a> Adapter<'a> {
    pub fn new(planner: &'a dyn Planner, runner: &'a dyn Runner, judge: &'a dyn Judge) -> Self {
        Self {
            planner,
            runner,
            judge,
            estimate: Estimate {
                memory_kib: 8192,
                tokens: 0,
                micro_usd: 0,
            },
        }
    }
}
