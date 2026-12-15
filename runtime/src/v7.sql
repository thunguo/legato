-- Keep ids, references, queues, indexes and write barriers during the table rebuild.
PRAGMA legacy_alter_table=ON;
ALTER TABLE turns RENAME TO v6_turns;
CREATE TABLE turns (
  id INTEGER PRIMARY KEY, session INTEGER NOT NULL REFERENCES sessions,
  client_key TEXT NOT NULL UNIQUE, harness TEXT NOT NULL CHECK(length(harness) BETWEEN 1 AND 64),
  prompt TEXT NOT NULL, plan_mode INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL CHECK (state IN
    ('queued','running','waiting','done','failed','unknown','cancelled','blocked')),
  handoff TEXT, native TEXT, cancel INTEGER NOT NULL DEFAULT 0, error TEXT,
  started INTEGER, ended INTEGER, created INTEGER NOT NULL DEFAULT (unixepoch())
);

INSERT INTO turns SELECT * FROM v6_turns;
DROP TABLE v6_turns;
CREATE INDEX IF NOT EXISTS schedule ON turns(state,id);
CREATE UNIQUE INDEX IF NOT EXISTS active ON turns(session) WHERE state IN ('running','waiting');
CREATE TRIGGER IF NOT EXISTS pause_after_turn AFTER UPDATE OF state ON turns
WHEN NEW.state IN ('failed','cancelled','unknown') AND OLD.state<>NEW.state
BEGIN
  UPDATE turns SET state='blocked' WHERE session=NEW.session AND id>NEW.id AND state='queued';
  UPDATE rounds SET state='failed',problem='前序任务未完成，未自动派发。请核对后重新发送。'
    WHERE parent=NEW.session AND anchor>NEW.id AND state='queued';
END;
CREATE TRIGGER clear_writer AFTER UPDATE OF state ON turns
WHEN NEW.state IN ('done','failed','unknown','cancelled')
BEGIN DELETE FROM writers WHERE turn=NEW.id; END;
PRAGMA legacy_alter_table=OFF;
CREATE TABLE connectors(id TEXT PRIMARY KEY, title TEXT NOT NULL, path TEXT NOT NULL, args TEXT NOT NULL, active INTEGER DEFAULT 1);
CREATE TABLE capabilities(id TEXT PRIMARY KEY,source TEXT NOT NULL,doc TEXT NOT NULL,checked INTEGER DEFAULT(unixepoch()));
CREATE TABLE hub_config(root TEXT PRIMARY KEY, rev INTEGER NOT NULL, doc TEXT NOT NULL, previous TEXT);
CREATE TABLE classifiers(session INTEGER PRIMARY KEY REFERENCES sessions, turn INTEGER REFERENCES turns, targets TEXT NOT NULL);
CREATE TABLE quota_limits(id TEXT PRIMARY KEY, until_at INTEGER NOT NULL);
PRAGMA user_version=7;
