use super::*;
use serde::{Deserialize, Serialize};
use std::time::Instant;

// Bind a sealed comparison to exactly one revision, including the triggering event.
// A report that happens to name the same judgements cannot authorize a different candidate.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trial {
    version: i64,
    parent: i64,
    generation: i64,
    revision: i64,
    event: String,
    report: engine::Report,
}

fn finish_trial(db: &Connection, id: i64, report: engine::Report) -> Result<()> {
    let (parent,generation,revision,event)=db.query_row(
        "SELECT parent,base_generation,revision,event FROM versions WHERE version=? AND state='testing'",
        [id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let trial = Trial {
        version: id,
        parent,
        generation,
        revision,
        event,
        report,
    };
    ensure!(
        db.execute(
            "UPDATE versions SET state=?,report=? WHERE version=? AND state='testing'",
            params![trial.report.decision, to_string(&trial)?, id]
        )? == 1,
        "comparison interrupted"
    );
    Ok(())
}

pub(super) fn load_report(db: &Connection, id: i64) -> Result<Option<engine::Report>> {
    let mut statement = db.prepare(
        "SELECT report,parent,base_generation,revision,event FROM versions WHERE version=?",
    )?;
    let mut rows = statement.query([id])?;
    let row = rows.next()?.context("unknown version")?;
    let Some(saved) = row.get::<_, Option<String>>(0)? else {
        return Ok(None);
    };
    let trial: Trial = from_str(&saved)?;
    ensure!(
        trial.version == id
            && trial.parent == row.get::<_, i64>(1)?
            && trial.generation == row.get::<_, i64>(2)?
            && trial.revision == row.get::<_, i64>(3)?
            && trial.event == row.get::<_, String>(4)?,
        "trial binding mismatch"
    );
    Ok(Some(trial.report))
}

/// Recheck both ballots for both cases under the frozen policy, inside the switch transaction.
fn verify_win(db: &Connection, id: i64, policy: &Policy) -> Result<()> {
    let report = load_report(db, id)?.context("blind trial missing")?;
    let (old,new):(String,String)=db.query_row(
        "SELECT b.judgement,c.judgement FROM versions c JOIN versions b ON c.parent=b.version WHERE c.version=?",
        [id],|r|Ok((r.get(0)?,r.get(1)?)))?;
    ensure!(
        engine::verified_acceptance(policy, &from_str(&old)?, &from_str(&new)?, &report),
        "blind trial did not establish a win"
    );
    Ok(())
}

// Re-opened work must still have a valid win under the policy it originally passed.
// A later user decision can change the policy for new trials.
pub(super) fn verify_selected(db: &Connection, id: i64) -> Result<()> {
    if id == 1 {
        return Ok(());
    }
    let policy: String = db.query_row(
        "SELECT policy FROM goals JOIN versions USING(revision) WHERE version=?",
        [id],
        |r| r.get(0),
    )?;
    verify_win(db, id, &from_str(&policy)?)
}

impl Research {
    pub(crate) fn new(p: &Policy, principles: Vec<String>, rejected: Vec<Judgement>) -> Self {
        Self {
            roots: roots(),
            principles,
            goal: p.goal.clone(),
            objective: p.objective.clone(),
            constraints: p.constraints.clone(),
            allowed: p.allowed.clone(),
            protected: p.protected.clone(),
            metric: p.metric.clone(),
            rejected,
        }
    }
}

fn rejected(db: &Connection, h: &Head) -> Result<Vec<Judgement>> {
    let mut q=db.prepare("SELECT judgement FROM versions WHERE revision=? AND parent=? AND state IN ('reject','retired') ORDER BY version DESC LIMIT 8")?;
    let mut rows = q.query(params![h.revision, h.version])?;
    let mut result = vec![];
    while let Some(r) = rows.next()? {
        result.push(from_str(&r.get::<_, String>(0)?)?)
    }
    Ok(result)
}

fn previous(db: &Connection, h: &Head, event: &str, p: &Proposal) -> Result<Option<i64>> {
    Ok(db.query_row("SELECT version FROM versions WHERE base_generation=? AND revision=? AND event=? AND judgement=?",
        params![h.generation,h.revision,event,to_string(&p.judgement)?],|r|r.get(0)).optional()?)
}

fn eligible(db: &Connection, h: &Head, event: &str) -> Result<Observation> {
    let obs = observation(db, event)?.context("unknown event")?;
    ensure!(
        obs.version == h.version && is_current(db, h, &obs.task)?,
        "old observation"
    );
    ensure!(
        matches!(
            obs.kind,
            Kind::Failure | Kind::Feedback | Kind::Counterexample | Kind::Measurement
        ),
        "not a research trigger"
    );
    ensure!(obs.evidence.is_some(), "missing observation evidence");
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM observations WHERE corrects=?)",
            [event],
            |r| r.get::<_, bool>(0)
        )?,
        "superseded observation"
    );
    Ok(obs)
}

fn is_current(db: &Connection, h: &Head, task: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE task=? AND generation=? AND revision=?)",
        params![task, h.generation, h.revision],
        |r| r.get(0),
    )?)
}

fn reserve(db: &Connection, h: &Head, estimate: Estimate) -> Result<bool> {
    let b = &h.policy.budget;
    if estimate.memory_kib == 0 || estimate.memory_kib > b.memory_kib {
        return Ok(false);
    }
    Ok(db.execute(
        "UPDATE usage SET attempts=attempts+1,tokens=tokens+?1,micro_usd=micro_usd+?2
        WHERE revision=?3 AND attempts<?4 AND tokens+?1<=?5 AND micro_usd+?2<=?6",
        params![
            estimate.tokens,
            estimate.micro_usd,
            h.revision,
            b.trials,
            b.tokens,
            b.micro_usd
        ],
    )? == 1)
}

fn insert(
    db: &Connection,
    h: &Head,
    event: &str,
    p: &Proposal,
    automatic: bool,
    estimate: Estimate,
) -> Result<i64> {
    engine::check_proposal(&h.policy, &h.judgement, p)?;
    db.execute("INSERT INTO versions(parent,base_generation,revision,event,hypothesis,judgement,state,automatic,reservation)
        VALUES(?,?,?,?,?,?,'pending',?,?)",
        params![h.version,h.generation,h.revision,event,p.hypothesis,to_string(&p.judgement)?,automatic,to_string(&estimate)?])?;
    let version = db.last_insert_rowid();
    audit(
        db,
        "propose",
        json!({"version":version,"event":event,"generation":h.generation,"revision":h.revision,"automatic":automatic}),
    )?;
    Ok(version)
}

fn valid_base(db: &Connection, h: &Head, id: i64) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM versions v WHERE version=? AND parent=? AND
        base_generation=? AND revision=? AND NOT EXISTS(SELECT 1 FROM observations WHERE corrects=v.event))",
        params![id,h.version,h.generation,h.revision],|r|r.get(0))?)
}

fn stale(db: &Connection, id: i64) -> Result<Value> {
    db.execute("UPDATE versions SET state='stale' WHERE version=?", [id])?;
    audit(
        db,
        "stale",
        json!({"version":id,"reason":"base, policy or observation changed"}),
    )?;
    summary(db, id)
}

fn stopped(db: &Connection, event: &str, reason: &str) -> Result<Value> {
    let value = json!({"event":event,"state":"hold","reason":reason,
    "resume":match reason{
        "budget"=>"host must approve sufficient resources",
        "no_change"=>"wait for new evidence",
        "stale"=>"resolve current version and record fresh evidence",
        _=>"check inputs and submit a new observation"
    }});
    audit(db, "stop", value.clone())?;
    Ok(value)
}

impl Core {
    pub(super) fn propose(
        &mut self,
        adapter: &Adapter<'_>,
        event: &str,
        p: &Proposal,
    ) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let h = head(&tx)?;
        eligible(&tx, &h, event)?;
        ensure!(
            adapter.judge.evaluator() == h.policy.evaluator,
            "wrong adapter"
        );
        let estimate = adapter.estimate;
        engine::check_proposal(&h.policy, &h.judgement, p)?;
        let existing = previous(&tx, &h, event, p)?;
        let result = if let Some(id) = existing {
            summary(&tx, id)?
        } else if rejected(&tx, &h)?.contains(&p.judgement) {
            stopped(&tx, event, "prior_counterexample")?
        } else if reserve(&tx, &h, estimate)? {
            let id = insert(&tx, &h, event, p, false, estimate)?;
            summary(&tx, id)?
        } else {
            stopped(&tx, event, "budget")?
        };
        tx.commit()?;
        Ok(result)
    }

    /// Exactly one automated suggestion per event. Crashes spend the reservation and fail closed.
    pub(super) fn evolve(&mut self, adapter: &Adapter<'_>, event: &str) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior: Option<(String, Option<i64>)> = tx
            .query_row(
                "SELECT state,candidate FROM automation WHERE event=?",
                [event],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((state, id)) = prior {
            tx.commit()?;
            return match id {
                Some(id) => self.finish(adapter, id),
                None => Ok(json!({"event":event,"state":state,"duplicate":true})),
            };
        }
        let h = head(&tx)?;
        let obs = observation(&tx, event)?.context("unknown event")?;
        if !matches!(
            obs.kind,
            Kind::Failure | Kind::Feedback | Kind::Counterexample | Kind::Measurement
        ) {
            return Ok(json!({"state":"reuse","version":h.version}));
        }
        if obs.evidence.is_none() || obs.version != h.version || !is_current(&tx, &h, &obs.task)? {
            let out = stopped(
                &tx,
                event,
                if obs.evidence.is_none() {
                    "missing_evidence"
                } else {
                    "stale"
                },
            )?;
            tx.commit()?;
            return Ok(out);
        }
        eligible(&tx, &h, event)?;
        ensure!(
            adapter.judge.evaluator() == h.policy.evaluator,
            "wrong adapter"
        );
        let estimate = adapter.estimate;
        if !reserve(&tx, &h, estimate)? {
            let out = stopped(&tx, event, "budget")?;
            tx.commit()?;
            return Ok(out);
        }
        tx.execute(
            "INSERT INTO automation(event,state) VALUES(?,'suggesting')",
            [event],
        )?;
        audit(
            &tx,
            "research",
            json!({"event":event,"revision":h.revision,"version":h.version}),
        )?;
        let recent = search(&tx, None, 5)?;
        let context = Research::new(&h.policy, verify(&tx, &self.scope)?, rejected(&tx, &h)?);
        tx.commit()?;

        let start = Instant::now();
        let suggestion = engine::suggest(adapter, &h.policy, &h.judgement, &obs, &recent, &context);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = head(&tx)?;
        let status: String =
            tx.query_row("SELECT state FROM automation WHERE event=?", [event], |r| {
                r.get(0)
            })?;
        ensure!(status == "suggesting", "research interrupted");
        let reason = if h.revision != now.revision
            || h.generation != now.generation
            || eligible(&tx, &now, event).is_err()
        {
            Some("stale")
        } else if start.elapsed() >= Duration::from_millis(h.policy.budget.timeout_ms.into()) {
            Some("timeout")
        } else {
            match &suggestion {
                Err(_) => Some("invalid_proposal"),
                Ok(None) => Some("no_change"),
                Ok(Some(p)) if context.rejected.contains(&p.judgement) => {
                    Some("prior_counterexample")
                }
                _ => None,
            }
        };
        if let Some(reason) = reason {
            tx.execute(
                "UPDATE automation SET state=? WHERE event=?",
                params![reason, event],
            )?;
            let out = stopped(&tx, event, reason)?;
            tx.commit()?;
            return Ok(out);
        }
        let proposal = suggestion?.context("missing suggestion")?;
        let existing = previous(&tx, &h, event, &proposal)?;
        let id = match existing {
            Some(id) => id,
            None => insert(&tx, &h, event, &proposal, true, estimate)?,
        };
        tx.execute(
            "UPDATE automation SET state='proposed',candidate=? WHERE event=?",
            params![id, event],
        )?;
        tx.commit()?;
        self.finish(adapter, id)
    }

    fn finish(&mut self, adapter: &Adapter<'_>, id: i64) -> Result<Value> {
        let out = self.evaluate(adapter, id)?;
        if out["state"] == "accept" {
            self.activate(id)
        } else {
            Ok(out)
        }
    }

    pub(super) fn evaluate(&mut self, adapter: &Adapter<'_>, id: i64) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let h = head(&tx)?;
        let (state, judgement): (String, String) = tx.query_row(
            "SELECT state,judgement FROM versions WHERE version=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if state != "pending" {
            return summary(&tx, id);
        }
        if !valid_base(&tx, &h, id)? {
            let out = stale(&tx, id)?;
            tx.commit()?;
            return Ok(out);
        }
        let reservation: String = tx.query_row(
            "SELECT reservation FROM versions WHERE version=?",
            [id],
            |r| r.get(0),
        )?;
        ensure!(
            from_str::<Estimate>(&reservation)? == adapter.estimate,
            "reservation mismatch"
        );
        tx.execute("UPDATE versions SET state='testing' WHERE version=?", [id])?;
        audit(
            &tx,
            "testing",
            json!({"version":id,"evaluator":h.policy.evaluator}),
        )?;
        tx.commit()?;

        let judgement: Judgement = from_str(&judgement)?;
        let start = Instant::now();
        let report = engine::compare(adapter, &h.policy, &h.judgement, &judgement);
        let elapsed = start.elapsed().as_micros() as u64;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        audit(
            &tx,
            "evaluate",
            json!({"version":id,"protocol":"blind-ab-v1","decision":report.decision,"reason":report.reason,"elapsed_us":elapsed}),
        )?;
        finish_trial(&tx, id, report)?;
        let out = if valid_base(&tx, &head(&tx)?, id)? {
            summary(&tx, id)?
        } else {
            stale(&tx, id)?
        };
        tx.commit()?;
        Ok(out)
    }

    pub(super) fn activate(&mut self, id: i64) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let h = head(&tx)?;
        let state: String =
            tx.query_row("SELECT state FROM versions WHERE version=?", [id], |r| {
                r.get(0)
            })?;
        if state != "accept" {
            return summary(&tx, id);
        }
        if !valid_base(&tx, &h, id)? {
            let out = stale(&tx, id)?;
            tx.commit()?;
            return Ok(out);
        }
        verify_win(&tx, id, &h.policy)?;
        tx.execute(
            "UPDATE versions SET state='retired' WHERE version=?",
            [h.version],
        )?;
        tx.execute("UPDATE versions SET state='active' WHERE version=?", [id])?;
        tx.execute(
            "INSERT INTO switches(version,revision,reason) VALUES(?,?,'criteria_met')",
            params![id, h.revision],
        )?;
        let generation = tx.last_insert_rowid();
        audit(
            &tx,
            "activate",
            json!({"version":id,"previous":h.version,"generation":generation,"revision":h.revision}),
        )?;
        let mut out = summary(&tx, id)?;
        out["generation"] = json!(generation);
        tx.commit()?;
        Ok(out)
    }

    /// Host-only. Call after stopping other workers. Never replay billable work implicitly.
    pub fn recover_interrupted(&mut self, reason: &str) -> Result<usize> {
        check_text(reason, 4096)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let plans = tx.execute(
            "UPDATE automation SET state='interrupted' WHERE state='suggesting'",
            [],
        )?;
        let interrupted = tx
            .prepare("SELECT version FROM versions WHERE state='testing'")?
            .query_map([], |row| row.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let tests = interrupted.len();
        for id in interrupted {
            finish_trial(&tx, id, engine::Report::hold("interrupted"))?;
        }
        audit(
            &tx,
            "recover",
            json!({"reason":reason,"plans":plans,"tests":tests}),
        )?;
        tx.commit()?;
        Ok(plans + tests)
    }

    /// Host-only. Restores the last parent in the same policy revision.
    pub fn rollback(&mut self, generation: i64, reason: &str) -> Result<Value> {
        check_text(reason, 4096)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let h = head(&tx)?;
        ensure!(generation == h.generation, "generation conflict");
        let id = tx
            .query_row(
                "SELECT parent FROM versions WHERE version=?",
                [h.version],
                |r| r.get::<_, Option<i64>>(0),
            )?
            .context("no previous version")?;
        ensure!(
            tx.query_row("SELECT revision FROM versions WHERE version=?", [id], |r| r
                .get::<_, i64>(0))?
                == h.revision,
            "re-evaluate under current policy"
        );
        // A rollback can restore the original seed or a previously tested parent only.
        if id != 1 {
            verify_win(&tx, id, &h.policy)?;
        }
        tx.execute(
            "UPDATE versions SET state='retired' WHERE version=?",
            [h.version],
        )?;
        tx.execute("UPDATE versions SET state='active' WHERE version=?", [id])?;
        tx.execute(
            "INSERT INTO switches(version,revision,reason) VALUES(?,?,?)",
            params![id, h.revision, reason],
        )?;
        let out = json!({"version":id,"previous":h.version,"generation":tx.last_insert_rowid(),"reason":reason});
        audit(&tx, "rollback", out.clone())?;
        tx.commit()?;
        Ok(out)
    }
}
