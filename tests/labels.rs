//! Test iterative proposals and remembered counterexamples with synthetic labels.
use anyhow::Result;
use growth_core::*;
use serde_json::json;

struct Labels;

fn transform(source: &str, steps: &[String]) -> Option<String> {
    let mut s = source.to_owned();
    for step in steps {
        s = match step.as_str() {
            "copy" => s,
            "lower" => s.to_lowercase(),
            "trim" => s.trim().to_owned(),
            "join" => s.replace('_', " "),
            _ => return None,
        }
    }
    Some(s)
}

// The independent check receives only the original case and the produced string.
fn inspect(source: &str, output: &str) -> (u32, bool) {
    let loss = u32::from(output.trim() != output) + u32::from(output.contains('_'));
    let letters = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    (loss, letters(source) == letters(output))
}

impl Adapter for Labels {
    fn evaluator(&self) -> &str {
        "labels-v1"
    }
    fn suggest(&self, _: &[String], _: &Observation, _: &[Observation]) -> Option<Proposal> {
        None
    }
    fn plan(
        &self,
        ctx: &Research,
        current: &[String],
        event: &Observation,
        _: &[Observation],
    ) -> Option<Proposal> {
        if event.kind != Kind::Failure {
            return None;
        }
        for op in &ctx.allowed {
            if current.contains(op) {
                continue;
            }
            let mut steps = current.to_owned();
            steps.push(op.clone());
            if !ctx.rejected.contains(&steps) {
                return Some(Proposal {
                    hypothesis: format!(
                        "Try {op} to reduce {} while preserving {:?}",
                        ctx.metric, ctx.protected
                    ),
                    steps,
                });
            }
        }
        None
    }
    fn measure(&self, case_id: &str, steps: &[String]) -> Option<Measurement> {
        let input = match case_id {
            "a" => " Alpha_Beta ",
            "b" => " New_Town",
            _ => return None,
        };
        let output = transform(input, steps)?;
        let (loss, ok) = inspect(input, &output);
        Some(Measurement {
            case_id: case_id.into(),
            evaluator: self.evaluator().into(),
            unit: "count".into(),
            loss,
            preserved: [("letters".into(), ok)].into(),
            evidence: format!("labels-v1-{case_id}-{}", steps.join("-")),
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
        initial: vec!["copy".into()],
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
    for i in 1..=5 {
        let mut core = Core::open(&path, &setup.scope)?;
        let active = core.run(
            &Labels,
            Input {
                api: 1,
                request: Request::Resolve {
                    query: None,
                    limit: Some(1),
                },
            },
        )?;
        let steps: Steps = serde_json::from_value(active["steps"].clone())?;
        let result = Labels.measure("a", &steps).unwrap();
        if result.loss == 0 {
            assert_eq!(steps, ["copy", "trim", "join"]);
            assert_eq!(i, 5);
            return Ok(());
        }
        let req = json!({"api":1,"request":{"op":"process","observation":{
            "event":format!("issue-{i}"),"task":format!("task-{i}"),"version":active["version"],"kind":"failure",
            "note":"formatting defects","value":result.loss,"unit":result.unit,"evidence":result.evidence}}});
        let decision = core.run(&Labels, serde_json::from_value(req)?)?;
        // Lowercasing violates the spelling constraint at each new baseline.
        // The next session must skip that rejected edit and try another.
        if i % 2 == 1 {
            assert_eq!(decision["state"], "reject");
            assert_eq!(decision["reason"], "protection_failed");
        } else {
            assert_eq!(decision["state"], "active");
        }
    }
    anyhow::bail!("budget exhausted")
}
