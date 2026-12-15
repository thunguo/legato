-- A document holds immutable graph revisions and their run snapshots. Mutating
-- commands read/compare/write in one IMMEDIATE transaction, including enqueue.
CREATE TABLE workflows (
 id INTEGER PRIMARY KEY, owner INTEGER NOT NULL REFERENCES sessions,
 doc TEXT NOT NULL CHECK(json_valid(doc)), active INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX wf_owner ON workflows(owner);
CREATE INDEX wf_active ON workflows(active);
CREATE TABLE flow_jobs(
 session INTEGER PRIMARY KEY REFERENCES sessions, flow INTEGER NOT NULL REFERENCES workflows,
 run INTEGER NOT NULL, node TEXT NOT NULL, version INTEGER NOT NULL
);
CREATE INDEX wf_children ON flow_jobs(flow,run);
CREATE TABLE flow_log(
 id INTEGER PRIMARY KEY, flow INTEGER NOT NULL REFERENCES workflows, run INTEGER NOT NULL,
 version INTEGER NOT NULL, node TEXT NOT NULL, detail TEXT NOT NULL, at INTEGER NOT NULL DEFAULT(unixepoch())
);
CREATE INDEX wf_history ON flow_log(flow,run,id);
CREATE TABLE flow_templates(id INTEGER PRIMARY KEY,title TEXT NOT NULL,graph TEXT NOT NULL);
CREATE TABLE writers(
 ticket INTEGER PRIMARY KEY AUTOINCREMENT, turn INTEGER NOT NULL REFERENCES turns,
 root TEXT NOT NULL, path TEXT NOT NULL, acquired INTEGER NOT NULL DEFAULT 0
);
CREATE TRIGGER clear_writer AFTER UPDATE OF state ON turns
WHEN NEW.state IN ('done','failed','unknown','cancelled')
BEGIN DELETE FROM writers WHERE turn=NEW.id; END;
PRAGMA user_version=4;
