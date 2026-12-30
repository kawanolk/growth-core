//! Local, scoped and evidence-gated skill evolution.
//! The host owns filesystem access, the adapter and policy. Expose only [Core::run] to a model.
mod legacy;
#[cfg(feature = "mcp")]
pub mod mcp;
mod model;
pub mod wire;
pub use model::*;
pub mod engine;
mod workflow;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, from_str, json, to_string};
use std::{path::Path, time::Duration};

pub const API_VERSION: u8 = 2;
pub const DB_VERSION: i64 = 3;
pub fn schema() -> Value {
    let mut schema = serde_json::to_value(schemars::schema_for!(Input)).expect("static schema");
    schema["properties"]["api"]["const"] = json!(API_VERSION);
    schema
}
pub fn roots() -> Value {
    json!({
        "version":1,
        "ja":{
            "/design-principles":"長期的に一貫した判断を行うための原則。",
            "/project-goals":"プロジェクト全体と各機能の成功をどのように測定するか。",
            "/empirical-research":"新しい要求やアイデアを既存の原則・スキルと照合し、実証的な検証によって判断する。"
        },
        "/design-principles":"durable principles that you use to make decisions",
        "/project-goals":"how do you measure success of the overall project and its subsystems?",
        "/empirical-research":"research new asks and ideas against your principles and skills, empirically checked"
    })
}

pub struct Core {
    db: Connection,
    scope: Scope,
}

struct Head {
    generation: i64,
    version: i64,
    revision: i64,
    judgement: Judgement,
    policy: Policy,
}

fn head(db: &Connection) -> Result<Head> {
    let (generation, version, judgement): (i64, i64, String) = db.query_row(
        "SELECT generation,version,judgement FROM switches s JOIN versions v USING(version)
         WHERE generation=(SELECT MAX(generation) FROM switches) AND v.state='active'
         AND s.revision=v.revision",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    workflow::verify_selected(db, version)?;
    let (revision, policy): (i64, String) = db.query_row(
        "SELECT revision,policy FROM goals ORDER BY revision DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(Head {
        generation,
        version,
        revision,
        judgement: from_str(&judgement)?,
        policy: from_str(&policy)?,
    })
}
fn audit(db: &Connection, action: &str, details: Value) -> Result<()> {
    db.execute(
        "INSERT INTO audit(action,details) VALUES(?,?)",
        params![action, to_string(&details)?],
    )?;
    Ok(())
}
fn check_text(text: &str, limit: usize) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= limit && !text.contains('\0'),
        "invalid text"
    );
    Ok(())
}
fn check_id(id: &str) -> Result<()> {
    check_text(id, 256)?;
    ensure!(
        id.trim() == id && !id.chars().any(char::is_control),
        "invalid identifier"
    );
    Ok(())
}
fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;
        PRAGMA cache_size=-1024; PRAGMA mmap_size=0; PRAGMA temp_store=FILE;",
    )?;
    Ok(db)
}
fn verify(db: &Connection, scope: &Scope) -> Result<Vec<String>> {
    let format: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        format == DB_VERSION,
        "expected a DB 3 database; never activate legacy trials"
    );
    let (bound, stored, principles): (String, String, String) = db.query_row(
        "SELECT scope,roots,principles FROM identity WHERE id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    ensure!(
        from_str::<Scope>(&bound)? == *scope && from_str::<Value>(&stored)? == roots(),
        "identity mismatch"
    );
    Ok(from_str(&principles)?)
}
fn insert_goal(db: &Connection, policy: &Policy, reason: &str) -> Result<i64> {
    check_text(reason, 4096)?;
    db.execute(
        "INSERT INTO goals(policy,reason) VALUES(?,?)",
        params![to_string(policy)?, reason],
    )?;
    let rev = db.last_insert_rowid();
    db.execute("INSERT INTO usage(revision) VALUES(?)", [rev])?;
    audit(db, "goal", json!({"revision":rev,"reason":reason}))?;
    Ok(rev)
}

impl Core {
    /// Host-only. Never overwrite an existing file.
    pub fn create(path: &Path, setup: &Setup) -> Result<Self> {
        Self::create_bound(path, setup, &[])
    }
    /// Pin non-secret host configuration bytes alongside the immutable identity.
    pub fn create_bound(path: &Path, setup: &Setup, binding: &[u8]) -> Result<Self> {
        engine::validate(setup)?;
        std::fs::File::create_new(path)?;
        let mut db = connect(path)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.execute(
            "INSERT INTO identity(id,scope,roots,principles,binding) VALUES(1,?,?,?,?)",
            params![
                to_string(&setup.scope)?,
                to_string(&roots())?,
                to_string(&setup.principles)?,
                binding
            ],
        )?;
        insert_goal(&tx, &setup.policy, "initial")?;
        tx.execute("INSERT INTO versions(base_generation,revision,hypothesis,judgement,state) VALUES(0,1,'initial',?,'active')",[to_string(&setup.initial)?])?;
        tx.execute(
            "INSERT INTO switches(version,revision,reason) VALUES(1,1,'initial')",
            [],
        )?;
        audit(
            &tx,
            "created",
            json!({"scope":setup.scope,"version":1,"roots_version":1}),
        )?;
        tx.commit()?;
        Ok(Self {
            db,
            scope: setup.scope.clone(),
        })
    }
    pub fn open(path: &Path, scope: &Scope) -> Result<Self> {
        Self::open_bound(path, scope, &[])
    }
    pub fn open_bound(path: &Path, scope: &Scope, binding: &[u8]) -> Result<Self> {
        let db = connect(path)?;
        verify(&db, scope)?;
        ensure!(
            db.query_row(
                "SELECT binding=? FROM identity WHERE id=1",
                [binding],
                |r| r.get::<_, bool>(0)
            )?,
            "host binding mismatch"
        );
        Ok(Self {
            db,
            scope: scope.clone(),
        })
    }
    /// Host-only, after an explicit user decision. Old proposals cannot be activated under new goals.
    pub fn approve_policy(
        &mut self,
        expected_revision: i64,
        policy: &Policy,
        reason: &str,
    ) -> Result<i64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let h = head(&tx)?;
        ensure!(h.revision == expected_revision, "revision conflict");
        engine::validate(&Setup {
            scope: self.scope.clone(),
            policy: policy.clone(),
            principles: verify(&tx, &self.scope)?,
            initial: h.judgement,
        })?;
        let rev = insert_goal(&tx, policy, reason)?;
        tx.commit()?;
        Ok(rev)
    }
    /// Host-only full measurements, including private verification examples.
    pub fn report(&self, version: i64) -> Result<Option<engine::Report>> {
        workflow::load_report(&self.db, version)
    }
    pub fn run(&mut self, adapter: &Adapter<'_>, input: Input) -> Result<Value> {
        ensure!(input.api == API_VERSION, "unsupported api");
        verify(&self.db, &self.scope)?;
        match input.request {
            Request::Resolve { query, limit } => self.resolve(query.as_deref(), limit),
            Request::Record { observation } => self.record(&observation),
            Request::Process { observation } => {
                self.record(&observation)?;
                self.evolve(adapter, &observation.event)
            }
            Request::Propose { event, proposal } => self.propose(adapter, &event, &proposal),
            Request::Evaluate { candidate } => self.evaluate(adapter, candidate),
            Request::Activate { candidate } => self.activate(candidate),
            Request::Evolve { event } => self.evolve(adapter, &event),
            Request::Diff { from, to } => self.diff(from, to),
            Request::History { before, limit } => self.history(before, limit),
            Request::Begin { task } => {
                check_id(&task)?;
                let tx = self
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let binding = bind(&tx, &task)?;
                tx.commit()?;
                Ok(binding)
            }
        }
    }
    fn record(&mut self, o: &Observation) -> Result<Value> {
        check_id(&o.event)?;
        check_id(&o.task)?;
        check_text(&o.note, 4096)?;
        if let Some(id) = &o.evidence {
            check_id(id)?
        }
        if let Some(unit) = &o.unit {
            check_id(unit)?
        }
        ensure!(
            o.unit.is_some() == o.value.is_some()
                && (o.kind != Kind::Measurement || o.value.is_some()),
            "measurement requires value and unit"
        );
        ensure!(
            (o.kind == Kind::Correction) == o.corrects.is_some(),
            "invalid correction"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(prior) = observation(&tx, &o.event)? {
            ensure!(prior == *o, "event id collision");
            return Ok(json!({"duplicate":true,"event":o.event}));
        }
        ensure!(
            bind(&tx, &o.task)?["version"] == o.version,
            "wrong task version"
        );
        if let Some(id) = &o.corrects {
            let prior = observation(&tx, id)?.context("missing original")?;
            ensure!(
                prior.version == o.version && prior.task == o.task,
                "correction outside task"
            );
        }
        tx.execute(
            "INSERT INTO observations(event,body,corrects) VALUES(?,?,?)",
            params![o.event, to_string(o)?, o.corrects],
        )?;
        audit(
            &tx,
            "record",
            json!({"event":o.event,"kind":o.kind,"version":o.version,"corrects":o.corrects}),
        )?;
        tx.commit()?;
        Ok(json!({"duplicate":false,"event":o.event,"status":"observation"}))
    }
    fn resolve(&mut self, query: Option<&str>, limit: Option<u8>) -> Result<Value> {
        let tx = self.db.transaction()?;
        let h = head(&tx)?;
        let mut policy = serde_json::to_value(&h.policy)?;
        policy.as_object_mut().unwrap().remove("holdout");
        let observations = search(&tx, query, limit.unwrap_or(3))?;
        let (attempts, tokens, cost): (u32, u32, u32) = tx.query_row(
            "SELECT attempts,tokens,micro_usd FROM usage WHERE revision=?",
            [h.revision],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let created: i64 = tx.query_row("SELECT created FROM identity", [], |r| r.get(0))?;
        let result = json!({"api":API_VERSION,"scope":self.scope,"roots":roots(),"applied_at":created,
            "principles":verify(&tx,&self.scope)?,"revision":h.revision,"policy":policy,
            "generation":h.generation,"version":h.version,"judgement":h.judgement,
            "basis":summary(&tx,h.version)?,"observations":observations,
            "reserved":{"trials":attempts,"tokens":tokens,"micro_usd":cost}});
        tx.commit()?;
        Ok(result)
    }
    fn diff(&mut self, from: i64, to: i64) -> Result<Value> {
        let tx = self.db.transaction()?;
        let old = summary(&tx, from)?;
        let new = summary(&tx, to)?;
        let a = &old["judgement"];
        let b = &new["judgement"];
        let changes: Vec<_> = ["principle", "goal", "research"]
            .into_iter()
            .filter(|&field| a[field] != b[field])
            .map(|field| json!({"field":field,"from":a[field],"to":b[field]}))
            .collect();
        Ok(json!({"from":old,"to":new,"changes":changes}))
    }
    fn history(&self, before: Option<i64>, limit: Option<u8>) -> Result<Value> {
        let mut q = self.db.prepare(
            "SELECT seq,action,details,created FROM audit WHERE seq<? ORDER BY seq DESC LIMIT ?",
        )?;
        let mut rows = q.query(params![
            before.unwrap_or(i64::MAX),
            limit.unwrap_or(10).min(50)
        ])?;
        let mut items = vec![];
        while let Some(r) = rows.next()? {
            items.push(json!({"seq":r.get::<_,i64>(0)?,"action":r.get::<_,String>(1)?,"details":from_str::<Value>(&r.get::<_,String>(2)?)?,"time":r.get::<_,i64>(3)?}));
        }
        Ok(json!({"items":items}))
    }
}

fn bind(db: &Connection, task: &str) -> Result<Value> {
    let h = head(db)?;
    if db.execute(
        "INSERT OR IGNORE INTO tasks VALUES(?,?,?)",
        params![task, h.generation, h.revision],
    )? == 1
    {
        audit(
            db,
            "begin",
            json!({"task":task,"generation":h.generation,"revision":h.revision}),
        )?;
    }
    let (generation,revision,version,judgement):(i64,i64,i64,String)=db.query_row(
        "SELECT t.generation,t.revision,s.version,v.judgement FROM tasks t JOIN switches s USING(generation)
        JOIN versions v USING(version) WHERE task=? AND v.state IN ('active','retired')
        AND s.revision=v.revision",[task],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    if version != h.version {
        workflow::verify_selected(db, version)?;
    }
    Ok(
        json!({"task":task,"generation":generation,"revision":revision,"version":version,"judgement":from_str::<Judgement>(&judgement)?}),
    )
}

fn observation(db: &Connection, event: &str) -> Result<Option<Observation>> {
    let body: Option<String> = db
        .query_row(
            "SELECT body FROM observations WHERE event=?",
            [event],
            |r| r.get(0),
        )
        .optional()?;
    Ok(body.map(|s| from_str(&s)).transpose()?)
}
fn search(db: &Connection, query: Option<&str>, limit: u8) -> Result<Vec<Observation>> {
    let term = query.unwrap_or_default();
    ensure!(term.len() <= 256, "query too long");
    let mut q=db.prepare("SELECT body FROM observations o WHERE instr(body,?)>0 AND NOT EXISTS(SELECT 1 FROM observations c WHERE c.corrects=o.event) ORDER BY seq DESC LIMIT ?")?;
    let mut rows = q.query(params![term, limit.min(20)])?;
    let mut result = vec![];
    while let Some(r) = rows.next()? {
        result.push(from_str(&r.get::<_, String>(0)?)?)
    }
    Ok(result)
}

fn summary(db: &Connection, version: i64) -> Result<Value> {
    let mut q = db.prepare(
        "SELECT parent,revision,event,hypothesis,judgement,state FROM versions WHERE version=?",
    )?;
    let mut rows = q.query([version])?;
    let row = rows.next()?.context("unknown version")?;
    let mut out = json!({"version":version,"parent":row.get::<_,Option<i64>>(0)?,"revision":row.get::<_,i64>(1)?,"event":row.get::<_,Option<String>>(2)?,
        "hypothesis":row.get::<_,String>(3)?,"judgement":from_str::<Judgement>(&row.get::<_,String>(4)?)?,"state":row.get::<_,String>(5)?});
    if let Some(r) = workflow::load_report(db, version)? {
        out["decision"] = json!(r.decision);
        out["reason"] = json!(r.reason);
        // No ballots, role mapping, verification case, or evidence keys in model-facing data.
        if let Some(training) = r.training {
            out["training"] = json!({"gain":training.gain});
        }
    }
    Ok(out)
}
