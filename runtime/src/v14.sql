-- A decision refers to a transition in the immutable write journal.
CREATE TABLE IF NOT EXISTS diff_marks(
 turn INTEGER REFERENCES turns, root TEXT, path TEXT, written INTEGER REFERENCES writes, part INTEGER,
 kept INTEGER NOT NULL, at INTEGER DEFAULT(unixepoch()), PRIMARY KEY(turn, root, path, written, part));
CREATE TABLE IF NOT EXISTS diff_notes(
 turn INTEGER REFERENCES turns, root TEXT, path TEXT, written INTEGER REFERENCES writes,
 line INTEGER, body TEXT, side TEXT, PRIMARY KEY(turn,root,path,written));
CREATE TABLE IF NOT EXISTS outcome_specs(root TEXT PRIMARY KEY, rev INTEGER, spec TEXT);
CREATE TABLE IF NOT EXISTS outcomes(
 anchor INTEGER PRIMARY KEY REFERENCES turns, owner INTEGER REFERENCES sessions,
 root TEXT, rev INTEGER, doc TEXT);
CREATE INDEX IF NOT EXISTS outcomes_owner ON outcomes(owner);
CREATE TABLE IF NOT EXISTS outcome_log(
 anchor INTEGER REFERENCES outcomes, rev INTEGER, doc TEXT, at INTEGER DEFAULT(unixepoch()),
 PRIMARY KEY(anchor,rev));
CREATE TABLE IF NOT EXISTS outcome_jobs(
 turn INTEGER PRIMARY KEY REFERENCES turns, anchor INTEGER REFERENCES outcomes, kind TEXT,
 point INTEGER REFERENCES points, batch TEXT, slot INTEGER, meta TEXT);
CREATE INDEX IF NOT EXISTS outcome_anchor ON outcome_jobs(anchor,turn);
CREATE TABLE IF NOT EXISTS outcome_signoffs(
 id INTEGER PRIMARY KEY, anchor INTEGER REFERENCES outcomes, item TEXT, revision INTEGER,
 point INTEGER REFERENCES points, note TEXT, at INTEGER DEFAULT(unixepoch()));
CREATE INDEX IF NOT EXISTS signoffs_anchor ON outcome_signoffs(anchor,id);
PRAGMA user_version=14;
