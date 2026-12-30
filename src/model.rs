use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

macro_rules! data {
    ($($item:item)*) => {$(
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        $item
    )*};
}

pub type Steps = Vec<String>;

data! {
    pub struct Scope { pub app: String, pub project: String, pub skill: String }
    pub struct Budget {
        pub trials: u32,
        pub timeout_ms: u32,
        pub memory_kib: u32,
        pub tokens: u32,
        pub micro_usd: u32,
    }
    pub struct Policy {
        pub goal: String, pub objective: String,
        pub constraints: Vec<String>,
        pub metric: String, pub unit: String,
        pub max_loss: u32, pub min_gain: u32,
        pub protected: Vec<String>,
        pub evaluator: String, pub training: String, pub holdout: String,
        pub allowed: Steps, pub budget: Budget,
    }
    pub struct Setup {
        pub scope: Scope, pub policy: Policy,
        pub principles: Vec<String>, pub initial: Steps,
    }
    pub struct Measurement {
        pub case_id: String, pub evaluator: String, pub unit: String,
        pub loss: u32, pub preserved: std::collections::BTreeMap<String,bool>,
        pub evidence: String,
    }
    pub struct Proposal { pub hypothesis: String, pub steps: Steps }
    pub struct Observation {
        pub event: String, pub task: String, pub version: i64,
        pub kind: Kind, pub note: String, pub evidence: Option<String>,
        pub value: Option<i64>, pub unit: Option<String>,
        pub corrects: Option<String>,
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
}

/// Conservative reservation for the entire trial, including suggestion and up to four measurements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Estimate {
    pub memory_kib: u32,
    pub tokens: u32,
    pub micro_usd: u32,
}

/// Proposer context intentionally excludes the private test input and score.
#[derive(Debug, Serialize)]
pub struct Research {
    pub roots: serde_json::Value,
    pub principles: Vec<String>,
    pub goal: String,
    pub objective: String,
    pub constraints: Vec<String>,
    pub allowed: Steps,
    pub protected: Vec<String>,
    pub metric: String,
    pub rejected: Vec<Steps>,
}

/// Trusted host implementation. Model output may supply proposals, never measurements.
pub trait Adapter {
    fn estimate(&self) -> Estimate {
        Estimate {
            memory_kib: 8192,
            tokens: 0,
            micro_usd: 0,
        }
    }
    fn evaluator(&self) -> &str;
    /// Optional planner for applications that use past counterexamples and goals.
    fn plan(
        &self,
        _context: &Research,
        current: &[String],
        observation: &Observation,
        recent: &[Observation],
    ) -> Option<Proposal> {
        self.suggest(current, observation, recent)
    }
    fn suggest(
        &self,
        current: &[String],
        observation: &Observation,
        recent: &[Observation],
    ) -> Option<Proposal>;
    fn measure(&self, case_id: &str, steps: &[String]) -> Option<Measurement>;
}
