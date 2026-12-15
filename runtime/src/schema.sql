CREATE TABLE IF NOT EXISTS sessions (
  id INTEGER PRIMARY KEY, title TEXT NOT NULL, cwd TEXT NOT NULL,
  created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE IF NOT EXISTS turns (
  id INTEGER PRIMARY KEY, session INTEGER NOT NULL REFERENCES sessions,
  client_key TEXT NOT NULL UNIQUE, harness TEXT NOT NULL CHECK(harness IN ('codex','claude')),
  prompt TEXT NOT NULL, plan_mode INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL CHECK (state IN
    ('queued','running','waiting','done','failed','unknown','cancelled','blocked')),
  handoff TEXT, native TEXT, cancel INTEGER NOT NULL DEFAULT 0, error TEXT,
  started INTEGER, ended INTEGER, created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX IF NOT EXISTS schedule ON turns(state,id);
CREATE UNIQUE INDEX IF NOT EXISTS active ON turns(session) WHERE state IN ('running','waiting');
CREATE TABLE IF NOT EXISTS messages (
  seq INTEGER PRIMARY KEY, turn INTEGER NOT NULL REFERENCES turns,
  role TEXT NOT NULL, body TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS by_turn ON messages(turn,seq);
CREATE TABLE IF NOT EXISTS bindings (
  session INTEGER NOT NULL REFERENCES sessions, harness TEXT NOT NULL,
  source TEXT NOT NULL, native TEXT NOT NULL, cursor INTEGER NOT NULL REFERENCES messages,
  PRIMARY KEY(session,harness)
);
CREATE TABLE IF NOT EXISTS questions (
  id INTEGER PRIMARY KEY, turn INTEGER NOT NULL REFERENCES turns,
  native_key TEXT NOT NULL, fields TEXT NOT NULL, answer TEXT,
  state TEXT NOT NULL CHECK(state IN ('pending','submitted','forwarded','closed','expired')),
  created INTEGER NOT NULL DEFAULT (unixepoch()), UNIQUE(turn,native_key)
);
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY, turn INTEGER NOT NULL REFERENCES turns, kind TEXT NOT NULL,
  data TEXT NOT NULL, created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX IF NOT EXISTS stream ON events(turn,id);
PRAGMA user_version=1;

CREATE TABLE IF NOT EXISTS service (singleton INTEGER PRIMARY KEY CHECK(singleton=1), stopping INTEGER NOT NULL);
INSERT OR IGNORE INTO service VALUES (1,0);
