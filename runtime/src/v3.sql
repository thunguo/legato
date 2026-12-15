-- The anchor belongs to the main timeline. Member sessions own their own
-- native cursors, queue and workspace, and never appear as top-level chats.
CREATE TABLE IF NOT EXISTS rounds (
  anchor INTEGER PRIMARY KEY REFERENCES turns, parent INTEGER NOT NULL REFERENCES sessions,
  mode TEXT NOT NULL CHECK(mode IN ('compare','talk','side')),
  state TEXT NOT NULL CHECK(state IN ('queued','running','paused','choice','done','dismissed','failed')),
  token TEXT NOT NULL UNIQUE, seed TEXT NOT NULL DEFAULT '[]', meta TEXT NOT NULL,
  picked INTEGER REFERENCES sessions, problem TEXT
);
CREATE INDEX IF NOT EXISTS round_queue ON rounds(parent,state);
CREATE TABLE IF NOT EXISTS members (
  session INTEGER PRIMARY KEY REFERENCES sessions, anchor INTEGER NOT NULL REFERENCES rounds,
  slot INTEGER NOT NULL, kind TEXT NOT NULL, prefs TEXT NOT NULL,
  UNIQUE(anchor,slot)
);
CREATE TABLE IF NOT EXISTS candidate_edits (
  session INTEGER NOT NULL REFERENCES members, path TEXT NOT NULL,
  original TEXT, updated TEXT NOT NULL, patch TEXT NOT NULL, PRIMARY KEY(session,path)
);
CREATE TABLE IF NOT EXISTS contributions (
  seq INTEGER PRIMARY KEY, anchor INTEGER NOT NULL REFERENCES rounds, after_turn INTEGER NOT NULL, body TEXT NOT NULL
);
-- A queued successor must never run as if an interrupted prerequisite succeeded.
CREATE TRIGGER IF NOT EXISTS pause_after_turn AFTER UPDATE OF state ON turns
WHEN NEW.state IN ('failed','cancelled','unknown') AND OLD.state<>NEW.state
BEGIN
  UPDATE turns SET state='blocked' WHERE session=NEW.session AND id>NEW.id AND state='queued';
  UPDATE rounds SET state='failed',problem='前序任务未完成，未自动派发。请核对后重新发送。'
    WHERE parent=NEW.session AND anchor>NEW.id AND state='queued';
END;
CREATE TRIGGER IF NOT EXISTS pause_after_round AFTER UPDATE OF state ON rounds
WHEN NEW.state IN ('failed','dismissed') AND OLD.state<>NEW.state
BEGIN
  UPDATE turns SET state='blocked' WHERE session=NEW.parent AND id>NEW.anchor AND state='queued';
  UPDATE rounds SET state='failed',problem='前一组未采纳结果，未自动派发。请核对后重新发送。'
    WHERE parent=NEW.parent AND anchor>NEW.anchor AND state='queued';
END;
PRAGMA user_version=3;
