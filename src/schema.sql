PRAGMA user_version = 2;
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
  event TEXT REFERENCES observations(event), hypothesis TEXT NOT NULL, steps TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('pending','testing','accept','reject','hold','active','retired','stale')),
  reservation TEXT,
  report TEXT, automatic INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL DEFAULT(unixepoch()),
  UNIQUE(revision,base_generation,event,steps)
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
