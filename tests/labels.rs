//! Test iterative proposals and remembered counterexamples with synthetic labels.
use anyhow::Result;
use growth_core::*;
use serde_json::json;

const SPELLING: &str = "Capitalization is part of a name.";
const FOLD: &str = "Only the sequence of letters matters, regardless of case.";
const RAW: &str = "All characters in a label may have meaning.";
const SPACING: &str = "Whitespace at the edges is incidental.";
const SEPARATORS: &str = "Outer whitespace is incidental and underscores separate words.";

struct LabelPlanner;
impl Planner for LabelPlanner {
    fn plan(
        &self,
        ctx: &Research,
        current: &Judgement,
        event: &Observation,
        _: &[Observation],
    ) -> Option<Proposal> {
        if event.kind != Kind::Failure {
            return None;
        }
        let next = match current.research.as_str() {
            RAW => SPACING,
            SPACING => SEPARATORS,
            _ => return None,
        };
        let alternatives = [
            Judgement {
                principle: FOLD.into(),
                ..current.clone()
            },
            Judgement {
                research: next.into(),
                ..current.clone()
            },
        ];
        let judgement = alternatives
            .into_iter()
            .find(|j| !ctx.rejected.contains(j))?;
        Some(Proposal {
            hypothesis: if judgement.principle != current.principle {
                "Case variation may be a formatting defect."
            } else {
                next
            }
            .into(),
            judgement,
        })
    }
}

struct LabelRenderer;
impl Runner for LabelRenderer {
    fn run(&self, case_id: &str, judgement: &Judgement) -> Option<Artifact> {
        let input = match case_id {
            "a" => " Alpha_Beta ",
            "b" => " New_Town",
            _ => return None,
        };
        let (style, mut output) = match judgement.research.as_str() {
            RAW => (0, input.to_owned()),
            SPACING => (1, input.trim().to_owned()),
            SEPARATORS => (2, input.trim().replace('_', " ")),
            _ => return None,
        };
        let fold = judgement.principle == FOLD;
        if fold {
            output = output.to_lowercase();
        }
        Some(Artifact {
            input: input.into(),
            output,
            evidence: format!("labels-v1-{case_id}-{style}-{fold}"),
        })
    }
}

struct LabelJudge;
impl LabelJudge {
    fn inspect(source: &str, output: &str) -> Score {
        let loss = u32::from(output.trim() != output) + u32::from(output.contains('_'));
        let letters = |s: &str| {
            s.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        };
        let preserved = [("letters".into(), letters(source) == letters(output))].into();
        Score { loss, preserved }
    }
}

impl Judge for LabelJudge {
    fn evaluator(&self) -> &str {
        "labels-v1"
    }

    fn judge(&self, pair: &BlindPair) -> Option<Ballot> {
        Some(Ballot {
            evaluator: self.evaluator().into(),
            unit: "count".into(),
            a: Self::inspect(&pair.input, &pair.a),
            b: Self::inspect(&pair.input, &pair.b),
        })
    }
}

#[test]
fn learn_across_multiple_sessions() -> Result<()> {
    let setup = Setup {
        scope: Scope {
            app: "labels".into(),
            project: "example".into(),
            skill: "normalize".into(),
        },
        principles: vec!["Preserve names".into()],
        initial: Judgement {
            principle: SPELLING.into(),
            goal: "Readable names with original spelling".into(),
            research: RAW.into(),
        },
        policy: Policy {
            goal: "Readable labels".into(),
            objective: "Reduce formatting defects".into(),
            constraints: vec!["Keep the original spelling".into()],
            metric: "defects".into(),
            unit: "count".into(),
            max_loss: 1,
            min_gain: 1,
            protected: vec!["letters".into()],
            evaluator: "labels-v1".into(),
            training: "a".into(),
            holdout: "b".into(),
            allowed: ["copy", "lower", "trim", "join"].map(String::from).into(),
            budget: Budget {
                trials: 5,
                timeout_ms: 2000,
                memory_kib: 32768,
                tokens: 0,
                micro_usd: 0,
            },
        },
    };
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("labels.db");
    Core::create(&path, &setup)?;
    let adapter = Adapter::new(&LabelPlanner, &LabelRenderer, &LabelJudge);
    for i in 1..=5 {
        let mut core = Core::open(&path, &setup.scope)?;
        let active = core.run(
            &adapter,
            Input {
                api: API_VERSION,
                request: Request::Resolve {
                    query: None,
                    limit: Some(1),
                },
            },
        )?;
        let judgement: Judgement = serde_json::from_value(active["judgement"].clone())?;
        let result = adapter.runner.run("a", &judgement).unwrap();
        let score = LabelJudge::inspect(&result.input, &result.output);
        if score.loss == 0 {
            assert_eq!(judgement.principle, SPELLING);
            assert_eq!(judgement.research, SEPARATORS);
            assert_eq!(result.output, "Alpha Beta");
            assert_eq!(active["version"], 5);
            assert_eq!(i, 5);
            return Ok(());
        }
        let req = json!({"api":API_VERSION,"request":{"op":"process","observation":{
            "event":format!("issue-{i}"),"task":format!("task-{i}"),"version":active["version"],"kind":"failure",
            "note":"formatting defects","value":score.loss,"unit":setup.policy.unit,"evidence":result.evidence}}});
        let decision = core.run(&adapter, serde_json::from_value(req)?)?;
        // Lowercasing violates the spelling constraint at each new baseline.
        // The next session must skip that rejected edit and try another.
        if i % 2 == 1 {
            assert_eq!(decision["state"], "reject");
            assert_eq!(decision["reason"], "protection_failed");
        } else {
            assert_eq!(decision["state"], "active");
            assert_eq!(decision["training"]["gain"], 1);
            assert_eq!(core.report(i + 1)?.unwrap().holdout.unwrap().gain, 1);
        }
    }
    anyhow::bail!("budget exhausted")
}
