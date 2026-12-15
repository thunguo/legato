CREATE TABLE auto_delivered(target TEXT PRIMARY KEY);
CREATE TABLE auto_settings(id INTEGER PRIMARY KEY CHECK(id=1),paused INTEGER NOT NULL DEFAULT 0,notify INTEGER NOT NULL DEFAULT 0);
INSERT INTO auto_settings(id) VALUES(1);
CREATE TABLE auto_rules(
 id INTEGER PRIMARY KEY, rev INTEGER NOT NULL DEFAULT 1, enabled INTEGER NOT NULL,
 doc TEXT NOT NULL, previous_memory TEXT, next INTEGER, baseline TEXT NOT NULL DEFAULT '{}', problem TEXT,
 removed INTEGER NOT NULL DEFAULT 0, updated INTEGER NOT NULL DEFAULT(unixepoch()));
CREATE TABLE auto_runs(
 session INTEGER PRIMARY KEY REFERENCES sessions, rule INTEGER NOT NULL REFERENCES auto_rules,
 rev INTEGER NOT NULL, spec TEXT NOT NULL, cause TEXT NOT NULL, context TEXT NOT NULL,
 started INTEGER NOT NULL, ended INTEGER, result TEXT, state TEXT NOT NULL DEFAULT 'running',
 turn INTEGER REFERENCES turns, flow INTEGER REFERENCES workflows, visible INTEGER NOT NULL DEFAULT 0,
 calls INTEGER, tokens INTEGER);
CREATE INDEX runs_by_rule ON auto_runs(rule,session);
CREATE TABLE auto_queue(
 id INTEGER PRIMARY KEY,rule INTEGER NOT NULL REFERENCES auto_rules, event TEXT NOT NULL, detail TEXT NOT NULL,
 due INTEGER NOT NULL,batch TEXT NOT NULL,session INTEGER REFERENCES auto_runs,skipped INTEGER NOT NULL DEFAULT 0,
 UNIQUE(rule,event));
CREATE INDEX due_events ON auto_queue(rule,session,skipped,due);
CREATE TABLE auto_drafts(session INTEGER PRIMARY KEY REFERENCES sessions,turn INTEGER UNIQUE NOT NULL REFERENCES turns,root TEXT NOT NULL);
CREATE TABLE notifications(id INTEGER PRIMARY KEY,tag TEXT NOT NULL UNIQUE,title TEXT NOT NULL,body TEXT NOT NULL,
 session INTEGER,rule INTEGER,created INTEGER NOT NULL DEFAULT(unixepoch()),seen INTEGER NOT NULL DEFAULT 0);
CREATE TABLE auto_changes(root TEXT NOT NULL,path TEXT NOT NULL,stamp TEXT NOT NULL,PRIMARY KEY(root,path));
CREATE VIEW auto_turns AS
 SELECT t.id AS turn,r.session,r.rule,r.rev,r.spec,r.ended,j.version AS graph_version,m.kind AS member
 FROM turns t LEFT JOIN members m ON m.session=t.session LEFT JOIN rounds g ON g.anchor=m.anchor
 LEFT JOIN flow_jobs j ON j.session=coalesce(g.parent,t.session)
 JOIN auto_runs r ON (t.id=r.turn OR m.anchor=r.turn OR (j.flow=r.flow AND j.run=1));
PRAGMA user_version=6;
