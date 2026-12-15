CREATE TABLE memories(
 id INTEGER PRIMARY KEY, scope TEXT NOT NULL CHECK(scope IN ('user','project','session','instruction')),
 root TEXT NOT NULL, owner INTEGER NOT NULL, body TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('pending','active','deleted')), rev INTEGER NOT NULL DEFAULT 1,
 source TEXT NOT NULL, previous TEXT, updated INTEGER NOT NULL DEFAULT(unixepoch())
);
CREATE INDEX memory_scope ON memories(scope,root,owner,state);
CREATE UNIQUE INDEX project_rule ON memories(root) WHERE scope='instruction' AND state='active';
CREATE TABLE extraction_policy(root TEXT PRIMARY KEY,harness TEXT NOT NULL);
CREATE TABLE memory_jobs(
 session INTEGER PRIMARY KEY REFERENCES sessions, owner INTEGER NOT NULL REFERENCES sessions,
 original INTEGER NOT NULL UNIQUE REFERENCES turns, turn INTEGER NOT NULL UNIQUE REFERENCES turns,
 status TEXT NOT NULL DEFAULT 'queued', detail TEXT
);
CREATE TABLE flow_context(
 id INTEGER PRIMARY KEY, owner INTEGER NOT NULL REFERENCES sessions, flow INTEGER NOT NULL REFERENCES workflows,
 run INTEGER NOT NULL, node TEXT NOT NULL, attempt TEXT NOT NULL, version INTEGER NOT NULL,
 title TEXT NOT NULL, body TEXT NOT NULL, origin TEXT NOT NULL, after_seq INTEGER NOT NULL,
 UNIQUE(flow,run,node,attempt)
);
CREATE INDEX return_session ON flow_context(owner,id);
CREATE TABLE input_receipts(
 turn INTEGER PRIMARY KEY REFERENCES turns, selection TEXT NOT NULL, sent TEXT NOT NULL,
 excluded TEXT NOT NULL, compressed INTEGER NOT NULL, resumed INTEGER NOT NULL
);
PRAGMA user_version=5;
