-- A run is owned by a session and optional task. Every dispatched operation
-- has one durable ticket. Never infer a remaining allowance from UI state.
CREATE TABLE IF NOT EXISTS missions (
 id INTEGER PRIMARY KEY, owner INTEGER NOT NULL REFERENCES sessions,
 goal INTEGER NOT NULL, origin INTEGER UNIQUE REFERENCES turns, flow INTEGER, run INTEGER,
 state TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 1, doc TEXT NOT NULL,
 created INTEGER NOT NULL DEFAULT(unixepoch()), UNIQUE(flow,run));
CREATE INDEX IF NOT EXISTS missions_by_session ON missions(owner,goal,state);
CREATE TABLE IF NOT EXISTS mission_steps(
 turn INTEGER PRIMARY KEY REFERENCES turns, mission INTEGER NOT NULL REFERENCES missions,
 kind TEXT NOT NULL, point INTEGER, claimed INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS mission_order ON mission_steps(mission,turn);
CREATE TABLE IF NOT EXISTS mandates(
 id INTEGER PRIMARY KEY, owner INTEGER NOT NULL REFERENCES sessions, goal INTEGER NOT NULL,
 root TEXT NOT NULL, topic TEXT NOT NULL, body TEXT NOT NULL, source INTEGER REFERENCES turns,
 quote TEXT NOT NULL, confidence TEXT NOT NULL, state TEXT NOT NULL, previous INTEGER REFERENCES mandates,
 created INTEGER NOT NULL DEFAULT(unixepoch()));
CREATE INDEX IF NOT EXISTS mandates_scope ON mandates(root,owner,goal,state);
CREATE UNIQUE INDEX IF NOT EXISTS active_mandate ON mandates(root, CASE WHEN root='' THEN owner ELSE 0 END, CASE WHEN root='' THEN goal ELSE 0 END, topic) WHERE state='active';
CREATE TABLE IF NOT EXISTS mission_calls(
 turn INTEGER NOT NULL REFERENCES turns, call TEXT NOT NULL, result TEXT NOT NULL, PRIMARY KEY(turn,call));
CREATE TABLE IF NOT EXISTS mission_clients(key TEXT PRIMARY KEY, touched INTEGER NOT NULL);
-- Small reverse index. Avoid parsing the full prompt history on every UI refresh.
CREATE TABLE IF NOT EXISTS mandate_inputs(
 decision INTEGER NOT NULL REFERENCES mandates, turn INTEGER NOT NULL REFERENCES turns ON DELETE CASCADE,
 PRIMARY KEY(decision,turn));
CREATE INDEX IF NOT EXISTS decisions_used_by_turn ON mandate_inputs(turn);
PRAGMA user_version=17;
