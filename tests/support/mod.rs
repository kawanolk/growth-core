//! Synthetic applications with separate planner, rendering and review roles.
use anyhow::{Result, bail};
use growth_core::{
    Adapter, Artifact, Ballot, BlindPair, Budget, Judge, Judgement, Kind, Observation, Planner,
    Policy, Proposal, Research, Runner, Scope, Score, Setup,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const ORIGINAL: &str = "Overall similarity is usually enough to judge fidelity.";
pub const LOCAL: &str =
    "The source gives evidence for local corrections only at the missing sites.";
pub const BROAD: &str = "A single omission suggests that the entire output needs correction.";
pub const UNCHANGED: &str = "The evidence is too weak to justify any correction.";
pub const LATE: &str = "Local corrections can compensate for the effects of a broad change.";

pub fn revised(current: &Judgement, research: &str) -> Judgement {
    Judgement {
        research: research.into(),
        ..current.clone()
    }
}

#[derive(Debug, Clone, Copy)]
struct Suggestion(&'static str);

#[derive(Debug, Clone, Copy)]
struct Application {
    cases: [&'static str; 2],
    render: fn(bool, &str) -> (String, String),
}

#[derive(Debug, Clone, Copy)]
struct Reviewer {
    evaluator: &'static str,
    unit: &'static str,
    inspect: fn(&str, &str) -> Option<Score>,
}

#[derive(Debug, Clone, Copy)]
pub struct Fixture {
    skill: &'static str,
    principle: &'static str,
    goal: &'static str,
    objective: &'static str,
    constraint: &'static str,
    metric: &'static str,
    protected: &'static [&'static str],
    planner: Suggestion,
    runner: Application,
    judge: Reviewer,
}

impl Fixture {
    pub fn adapter(&self) -> Adapter<'_> {
        Adapter::new(&self.planner, &self.runner, &self.judge)
    }
}

pub fn fixture(name: &str, project: &str) -> Result<(Setup, Fixture)> {
    let app = match name {
        "hair" => Fixture {
            skill: "tied-hair",
            principle: "Keep intentional styling intact when tying hair.",
            goal: "Tie the hair without exposing unintended scalp.",
            objective: "Eliminate visible gaps in all three rear views.",
            constraint: "Keep the loose silhouette, fixed fringe and intentional part.",
            metric: "visible-gaps",
            protected: &["silhouette", "fringe", "part"],
            planner: Suggestion("Lifting strands exposes the roots at the vacated sites."),
            runner: Application {
                cases: ["hair-low-v1", "hair-wide-high-v1"],
                render: hair,
            },
            judge: Reviewer {
                evaluator: "hair-projection-v1",
                unit: "gaps",
                inspect: inspect_hair,
            },
        },
        "document" => Fixture {
            skill: "convert",
            principle: "Preserve document structure during conversion.",
            goal: "Convert the source without losing headings.",
            objective: "Keep every heading at its original depth and position.",
            constraint: "Preserve table positions, rows, columns and cell values.",
            metric: "missing-headings",
            protected: &["tables"],
            planner: Suggestion("Only headings below the first level lose their style."),
            runner: Application {
                cases: ["doc-intro-v1", "doc-index-v1"],
                render: document,
            },
            judge: Reviewer {
                evaluator: "document-structure-v1",
                unit: "headings",
                inspect: inspect_document,
            },
        },
        _ => bail!("unknown fixture"),
    };
    let setup = Setup {
        scope: Scope {
            app: name.into(),
            project: project.into(),
            skill: app.skill.into(),
        },
        principles: vec![app.principle.into()],
        initial: Judgement {
            principle: app.principle.into(),
            goal: app.goal.into(),
            research: ORIGINAL.into(),
        },
        policy: Policy {
            goal: app.goal.into(),
            objective: app.objective.into(),
            constraints: vec![app.constraint.into()],
            metric: app.metric.into(),
            unit: app.judge.unit.into(),
            max_loss: 0,
            min_gain: 1,
            protected: app.protected.iter().copied().map(String::from).collect(),
            evaluator: app.judge.evaluator.into(),
            training: app.runner.cases[0].into(),
            holdout: app.runner.cases[1].into(),
            allowed: vec!["preview".into()],
            budget: Budget {
                trials: 12,
                timeout_ms: 2000,
                memory_kib: 32768,
                tokens: 0,
                micro_usd: 0,
            },
        },
    };
    Ok((setup, app))
}

impl Planner for Suggestion {
    fn plan(
        &self,
        _context: &Research,
        current: &Judgement,
        event: &Observation,
        _recent: &[Observation],
    ) -> Option<Proposal> {
        if !matches!(
            event.kind,
            Kind::Failure | Kind::Feedback | Kind::Counterexample
        ) || current.research == LOCAL
        {
            return None;
        }
        Some(Proposal {
            hypothesis: self.0.into(),
            judgement: revised(current, LOCAL),
        })
    }
}

impl Runner for Application {
    fn run(&self, case_id: &str, judgement: &Judgement) -> Option<Artifact> {
        let holdout = self.cases.iter().position(|&id| id == case_id)? == 1;
        // Model a finite set of responses to the notes. Only the host knows
        // the replay key. The reviewer sees the source and the rendered data.
        let index = [ORIGINAL, LOCAL, BROAD, UNCHANGED, LATE]
            .iter()
            .position(|&note| note == judgement.research)?;
        let (input, output) = (self.render)(holdout, &judgement.research);
        Some(Artifact {
            input,
            output,
            evidence: format!("run-{case_id}-{index}"),
        })
    }
}

impl Judge for Reviewer {
    fn evaluator(&self) -> &str {
        self.evaluator
    }

    fn judge(&self, pair: &BlindPair) -> Option<Ballot> {
        Some(Ballot {
            evaluator: self.evaluator.into(),
            unit: self.unit.into(),
            a: (self.inspect)(&pair.input, &pair.a)?,
            b: (self.inspect)(&pair.input, &pair.b)?,
        })
    }
}

// Grid coordinates (right, up, back). A cell can carry both scalp and hair.
type Point = (i32, i32, i32);

fn visible_gaps(scalp: &BTreeSet<Point>, strands: &BTreeSet<Point>, part: Point) -> u32 {
    let mut gaps = 0;
    for side in [-1, 0, 1] {
        // Orthographic views at -45, 0 and +45 degrees. Keep the nearest sample
        // in each pixel so occluded scalp does not count as a gap.
        let mut pixels = BTreeMap::new();
        for &point @ (x, y, z) in scalp.union(strands) {
            let sample = (z + side * x, point);
            let front = pixels.entry((x - side * z, y)).or_insert(sample);
            *front = sample.max(*front);
        }
        for (_, p) in pixels.into_values() {
            if p != part && !strands.contains(&p) {
                gaps += 1;
            }
        }
    }
    gaps
}

#[derive(Serialize, Deserialize)]
struct Head {
    scalp: BTreeSet<Point>,
    original: BTreeSet<Point>,
    part: Point,
    fringe: Point,
    tie: Point,
}

#[derive(Serialize, Deserialize)]
struct Hair {
    loose: BTreeSet<Point>,
    tied: BTreeSet<Point>,
}

fn hair(holdout: bool, note: &str) -> (String, String) {
    // Depth from the centreline outwards, mirrored on the left. The second
    // character has a wider, flatter back of the head and a higher side tie.
    let (depth, height, tie) = if holdout {
        (&[5, 5, 4, 3][..], 5, (1, 2, 6))
    } else {
        (&[4, 3, 2][..], 4, (0, 1, 5))
    };
    let radius = depth.len() as i32 - 1;
    let part = (0, height - 1, depth[0]);
    let fringe = (0, height - 1, -depth[0]);
    let scalp: BTreeSet<_> = (0..height)
        .flat_map(|y| (-radius..=radius).map(move |x| (x, y, depth[x.unsigned_abs() as usize])))
        .collect();
    let mut loose = scalp.clone();
    loose.remove(&part);
    loose.insert(fringe);
    let original = loose.clone();
    let mut tied = loose.clone();
    let mut lifted = Vec::new();
    for &p @ (x, y, _) in &scalp {
        if y < tie.1 && (x - tie.0).abs() <= 1 {
            lifted.push(p);
            tied.remove(&p);
        }
    }
    tied.insert(tie);
    if matches!(note, BROAD | LATE) {
        // Blanket coverage also widens the resting hair and fills the part.
        for &(x, y, z) in &original {
            loose.extend([(x - 1, y, z), (x + 1, y, z)]);
        }
        tied.extend(&loose);
        tied.extend(&scalp);
    }
    if matches!(note, LOCAL | LATE) {
        tied.extend(lifted);
    }
    let input = Head {
        scalp,
        original,
        part,
        fringe,
        tie,
    };
    (
        serde_json::to_string(&input).unwrap(),
        serde_json::to_string(&Hair { loose, tied }).unwrap(),
    )
}

fn inspect_hair(input: &str, output: &str) -> Option<Score> {
    let Head {
        scalp,
        original,
        part,
        fringe,
        ..
    } = serde_json::from_str(input).ok()?;
    let Hair { loose, tied } = serde_json::from_str(output).ok()?;
    let outline = |points: &BTreeSet<Point>| {
        points
            .iter()
            .map(|&(x, y, _)| (x, y))
            .collect::<BTreeSet<_>>()
    };
    let preserved = BTreeMap::from([
        ("silhouette".into(), outline(&loose) == outline(&original)),
        (
            "fringe".into(),
            loose.iter().filter(|p| p.2 < 0).eq([&fringe]),
        ),
        ("part".into(), !tied.contains(&part)),
    ]);
    Some(Score {
        loss: visible_gaps(&scalp, &tied, part),
        preserved,
    })
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
enum Block {
    Heading(usize, String),
    Paragraph(String),
    Row(Vec<String>),
}

fn document(holdout: bool, note: &str) -> (String, String) {
    // A tiny structured source format with one block per line. Row boundaries
    // and cell order are significant, even when two cells have the same text.
    let source = if holdout {
        "# Index\n## Fruit\n### Pears\n|Red|Red|Gold|\n|1|2|3|\n## Notes\nEnd"
    } else {
        "# Guide\nIntro\n## Supplies\n|Item|Count|\n|Paper|4|"
    };
    use Block::*;
    let input: Vec<_> = source
        .lines()
        .map(|line| {
            if line.starts_with('#') {
                let text = line.trim_start_matches('#');
                Heading(line.len() - text.len(), text.trim_start().into())
            } else if line.starts_with('|') {
                Row(line
                    .trim_matches('|')
                    .split('|')
                    .map(String::from)
                    .collect())
            } else {
                Paragraph(line.into())
            }
        })
        .collect();
    let mut output = input.clone();
    for block in &mut output {
        if let Heading(2.., text) = block {
            *block = Paragraph(text.clone());
        }
    }
    if matches!(note, BROAD | LATE) {
        for block in &mut output {
            if let Row(cells) = block {
                *block = Paragraph(cells[0].clone());
            }
        }
    }
    if matches!(note, LOCAL | BROAD | LATE) {
        for (src, dst) in input.iter().zip(&mut output) {
            if let Heading(..) = src {
                *dst = src.clone();
            }
        }
    }
    (
        serde_json::to_string(&input).unwrap(),
        serde_json::to_string(&output).unwrap(),
    )
}

fn inspect_document(input: &str, output: &str) -> Option<Score> {
    use Block::*;
    let input: Vec<Block> = serde_json::from_str(input).ok()?;
    let output: Vec<Block> = serde_json::from_str(output).ok()?;
    let mut missing = 0;
    let mut tables = true;
    for (index, src) in input.iter().enumerate() {
        let unchanged = output.get(index) == Some(src);
        match src {
            Heading(..) if !unchanged => missing += 1,
            Row(_) => tables &= unchanged,
            _ => {}
        }
    }
    Some(Score {
        loss: missing,
        preserved: BTreeMap::from([("tables".into(), tables)]),
    })
}
