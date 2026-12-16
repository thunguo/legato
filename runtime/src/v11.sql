-- One command targets one native turn. A write with no receipt must never be replayed.
CREATE TABLE guidance(
 id INTEGER PRIMARY KEY,turn INTEGER NOT NULL REFERENCES turns, body TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('queued','sent','accepted','rejected','expired','unknown')));
CREATE INDEX guidance_turn ON guidance(turn,id);
CREATE UNIQUE INDEX pending_guidance ON guidance(turn) WHERE state IN ('queued','sent');
CREATE TABLE revisions(turn INTEGER PRIMARY KEY REFERENCES turns, original INTEGER NOT NULL REFERENCES turns);
CREATE INDEX revision_family ON revisions(original,turn);
CREATE TABLE kept(turn INTEGER PRIMARY KEY REFERENCES turns);
CREATE TABLE media(id TEXT PRIMARY KEY, name TEXT NOT NULL, mime TEXT NOT NULL, bytes BLOB NOT NULL,created INTEGER NOT NULL DEFAULT(unixepoch()));
PRAGMA user_version=11;
