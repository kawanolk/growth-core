//! Synthetic adapters shared by the integration tests.
use anyhow::{Result, bail};
use growth_core::{
    Adapter, Budget, Kind, Measurement, Observation, Policy, Proposal, Scope, Setup,
};
use std::collections::{BTreeMap, BTreeSet};

const STEPS: [&str; 4] = ["baseline", "repair", "overcorrect", "noop"];
type Scores = (u32, BTreeMap<String, bool>);

#[derive(Debug, Clone, Copy)]
pub struct Fixture {
    skill: &'static str,
    principle: &'static str,
    goal: &'static str,
    objective: &'static str,
    constraint: &'static str,
    metric: &'static str,
    protected: &'static [&'static str],
    evaluator: &'static str,
    cases: [&'static str; 2],
    unit: &'static str,
    hypothesis: &'static str,
    run: fn(bool, &[String]) -> Scores,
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
            evaluator: "hair-projection-v1",
            cases: ["hair-low-v1", "hair-wide-high-v1"],
            unit: "gaps",
            hypothesis: "Lifting strands exposes their roots. Cover only the vacated sites.",
            run: hair,
        },
        "document" => Fixture {
            skill: "convert",
            principle: "Preserve document structure during conversion.",
            goal: "Convert the source without losing headings.",
            objective: "Keep every heading at its original depth and position.",
            constraint: "Preserve table positions, rows, columns and cell values.",
            metric: "missing-headings",
            protected: &["tables"],
            evaluator: "document-structure-v1",
            cases: ["doc-intro-v1", "doc-index-v1"],
            unit: "headings",
            hypothesis: "Nested heading styles are lost. Map each heading at its own depth.",
            run: document,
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
        initial: vec![STEPS[0].into()],
        policy: Policy {
            goal: app.goal.into(),
            objective: app.objective.into(),
            constraints: vec![app.constraint.into()],
            metric: app.metric.into(),
            unit: app.unit.into(),
            max_loss: 0,
            min_gain: 1,
            protected: app.protected.iter().copied().map(String::from).collect(),
            evaluator: app.evaluator.into(),
            training: app.cases[0].into(),
            holdout: app.cases[1].into(),
            allowed: STEPS.into_iter().map(String::from).collect(),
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

impl Adapter for Fixture {
    fn evaluator(&self) -> &str {
        self.evaluator
    }

    fn suggest(
        &self,
        current: &[String],
        event: &Observation,
        _recent: &[Observation],
    ) -> Option<Proposal> {
        if !matches!(
            event.kind,
            Kind::Failure | Kind::Feedback | Kind::Counterexample
        ) || current.iter().any(|op| op == "repair")
        {
            return None;
        }
        Some(Proposal {
            hypothesis: self.hypothesis.into(),
            steps: vec!["baseline".into(), "repair".into()],
        })
    }

    fn measure(&self, case_id: &str, steps: &[String]) -> Option<Measurement> {
        let holdout = self.cases.iter().position(|&id| id == case_id)? == 1;
        let (first, changes) = steps.split_first()?;
        if first != STEPS[0] || changes.iter().any(|s| !STEPS[1..].contains(&s.as_str())) {
            return None;
        }
        let (loss, preserved) = (self.run)(holdout, changes);
        // The four v1 operations have distinct initials. This replay key fits
        // even a 64-step trial and contains no private project artefacts.
        let replay: String = steps.iter().filter_map(|op| op.chars().next()).collect();
        Some(Measurement {
            case_id: case_id.into(),
            evaluator: self.evaluator.into(),
            unit: self.unit.into(),
            loss,
            preserved,
            evidence: format!("{}-{case_id}-{replay}", self.evaluator),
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

fn hair(holdout: bool, changes: &[String]) -> Scores {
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
    for op in changes {
        match op.as_str() {
            "repair" => tied.extend(&lifted),
            "overcorrect" => {
                // Blanket coverage also widens the resting hair and fills the part.
                for &(x, y, z) in &original {
                    loose.extend([(x - 1, y, z), (x + 1, y, z)]);
                }
                tied.extend(&loose);
                tied.extend(&scalp);
            }
            _ => {}
        }
    }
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
    (visible_gaps(&scalp, &tied, part), preserved)
}

fn document(holdout: bool, changes: &[String]) -> Scores {
    // A tiny structured source format with one block per line. Row boundaries
    // and cell order are significant, even when two cells have the same text.
    let source = if holdout {
        "# Index\n## Fruit\n### Pears\n|Red|Red|Gold|\n|1|2|3|\n## Notes\nEnd"
    } else {
        "# Guide\nIntro\n## Supplies\n|Item|Count|\n|Paper|4|"
    };
    #[derive(Clone, PartialEq)]
    enum Block<'a> {
        Heading(usize, &'a str),
        Paragraph(&'a str),
        Row(Vec<&'a str>),
    }
    use Block::*;
    let input: Vec<_> = source
        .lines()
        .map(|line| {
            if line.starts_with('#') {
                let text = line.trim_start_matches('#');
                Heading(line.len() - text.len(), text.trim_start())
            } else if line.starts_with('|') {
                Row(line.trim_matches('|').split('|').collect())
            } else {
                Paragraph(line)
            }
        })
        .collect();
    let mut output = input.clone();
    for block in &mut output {
        if let Heading(2.., text) = block {
            *block = Paragraph(text);
        }
    }
    for op in changes {
        if op == "noop" {
            continue;
        }
        for (src, dst) in input.iter().zip(&mut output) {
            match src {
                Heading(..) => *dst = src.clone(),
                Row(cells) if op == "overcorrect" => *dst = Paragraph(cells[0]),
                _ => {}
            }
        }
    }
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
    (missing, BTreeMap::from([("tables".into(), tables)]))
}
