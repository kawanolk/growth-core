PRAGMA user_version = 3;
CREATE TABLE identity (
  id INTEGER PRIMARY KEY CHECK(id=1),
  scope TEXT NOT NULL, roots TEXT NOT NULL, principles TEXT NOT NULL, binding BLOB NOT NULL,
  created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TRIGGER lock_identity BEFORE UPDATE ON identity BEGIN SELECT RAISE(ABORT,'immutable'); END;
CREATE TRIGGER keep_identity BEFORE DELETE ON identity BEGIN SELECT RAISE(ABORT,'immutable'); END;
CREATE TABLE goals (
  revision INTEGER PRIMARY KEY, policy TEXT NOT NULL, reason TEXT NOT NULL,
  created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE observations (
  seq INTEGER PRIMARY KEY, event TEXT UNIQUE NOT NULL,
  body TEXT NOT NULL, corrects TEXT REFERENCES observations(event),
  created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX corrections ON observations(corrects);
CREATE TABLE versions (
  version INTEGER PRIMARY KEY, parent INTEGER REFERENCES versions(version),
  base_generation INTEGER NOT NULL, revision INTEGER NOT NULL REFERENCES goals(revision),
  event TEXT REFERENCES observations(event), hypothesis TEXT NOT NULL, judgement TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('pending','testing','accept','reject','hold','active','retired','stale')),
  reservation TEXT,
  report TEXT, automatic INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL DEFAULT(unixepoch()),
  UNIQUE(revision,base_generation,event,judgement)
) STRICT;
CREATE UNIQUE INDEX auto_once ON versions(event) WHERE automatic=1;
CREATE INDEX trials ON versions(revision);
CREATE TABLE switches (
  generation INTEGER PRIMARY KEY, version INTEGER NOT NULL REFERENCES versions(version),
  revision INTEGER NOT NULL REFERENCES goals(revision), reason TEXT NOT NULL,
  created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE tasks (
  task TEXT PRIMARY KEY, generation INTEGER NOT NULL REFERENCES switches(generation),
  revision INTEGER NOT NULL REFERENCES goals(revision)
) STRICT;
CREATE UNIQUE INDEX one_current ON versions(state) WHERE state='active';
CREATE TRIGGER valid_start BEFORE INSERT ON versions
WHEN NOT (
   (NEW.state='active' AND NEW.parent IS NULL AND NEW.base_generation=0 AND NOT EXISTS(SELECT 1 FROM versions))
   OR (NEW.state='pending' AND NEW.parent IS NOT NULL AND NEW.event IS NOT NULL AND NEW.report IS NULL)
)
BEGIN SELECT RAISE(ABORT,'invalid initial state'); END;
CREATE TRIGGER selected_only BEFORE INSERT ON switches
WHEN NOT EXISTS(SELECT 1 FROM versions WHERE version=NEW.version AND state='active'
    AND revision=NEW.revision AND (version=1 OR report IS NOT NULL))
BEGIN SELECT RAISE(ABORT,'unverified switch'); END;
CREATE TRIGGER fixed_switch BEFORE UPDATE ON switches BEGIN SELECT RAISE(ABORT,'immutable switch'); END;
CREATE TRIGGER fixed_policy BEFORE UPDATE ON goals BEGIN SELECT RAISE(ABORT,'immutable policy'); END;
CREATE TRIGGER freeze_candidate BEFORE UPDATE OF version,parent,base_generation,revision,event,
    hypothesis,judgement,reservation,automatic ON versions
BEGIN SELECT RAISE(ABORT,'immutable candidate'); END;
CREATE TRIGGER freeze_report BEFORE UPDATE OF report ON versions
WHEN OLD.report IS NOT NULL OR OLD.state!='testing' OR NEW.report IS NULL
BEGIN SELECT RAISE(ABORT,'immutable trial'); END;
CREATE TRIGGER require_trial BEFORE UPDATE OF state ON versions
WHEN NOT (
   (OLD.state='pending' AND NEW.state IN ('testing','stale'))
   OR (OLD.state='testing' AND NEW.state IN ('accept','hold','reject') AND NEW.report IS NOT NULL)
   OR (OLD.state IN ('accept','hold','reject') AND NEW.state='stale')
   OR (OLD.state='accept' AND NEW.state='active' AND OLD.report IS NOT NULL)
   OR (OLD.state='active' AND NEW.state='retired')
   OR (OLD.state='retired' AND NEW.state='active'
       AND EXISTS(SELECT 1 FROM switches WHERE version=OLD.version))
)
BEGIN SELECT RAISE(ABORT,'invalid transition'); END;
CREATE TABLE audit (
  seq INTEGER PRIMARY KEY, action TEXT NOT NULL, details TEXT NOT NULL,
  created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE usage (
  revision INTEGER PRIMARY KEY REFERENCES goals(revision), attempts INTEGER NOT NULL DEFAULT 0,
  tokens INTEGER NOT NULL DEFAULT 0, micro_usd INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE automation (
  event TEXT PRIMARY KEY REFERENCES observations(event), state TEXT NOT NULL,
  candidate INTEGER REFERENCES versions(version)
) STRICT;
