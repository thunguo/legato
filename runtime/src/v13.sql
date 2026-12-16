-- The queue can be reordered without changing stable turn IDs or receipt keys.
CREATE INDEX IF NOT EXISTS turns_by_session ON turns(session,id);
CREATE TABLE IF NOT EXISTS lanes(turn INTEGER PRIMARY KEY REFERENCES turns, pos INTEGER NOT NULL, solo INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS task_lists(session INTEGER PRIMARY KEY REFERENCES sessions, rev INTEGER NOT NULL, items TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS task_history(id INTEGER PRIMARY KEY,session INTEGER REFERENCES sessions,rev INTEGER,at_seq INTEGER,source TEXT,origin INTEGER,items TEXT,created INTEGER DEFAULT(unixepoch()));
CREATE INDEX IF NOT EXISTS task_history_session ON task_history(session,id);
CREATE TABLE IF NOT EXISTS rescue_policy(session INTEGER PRIMARY KEY REFERENCES sessions,mode TEXT,target TEXT,rev INTEGER);
CREATE TABLE IF NOT EXISTS interruptions(turn INTEGER PRIMARY KEY REFERENCES turns, reason TEXT, suggested TEXT, resolved INTEGER DEFAULT 0, successor INTEGER REFERENCES turns);
CREATE TABLE IF NOT EXISTS final_replies(turn INTEGER PRIMARY KEY REFERENCES turns, source TEXT,native TEXT,body TEXT);
CREATE TABLE IF NOT EXISTS queue_flows(flow INTEGER PRIMARY KEY REFERENCES workflows, wait_for INTEGER REFERENCES turns, entries TEXT NOT NULL);
DROP TRIGGER IF EXISTS pause_after_turn;
CREATE TRIGGER pause_after_turn AFTER UPDATE OF state ON turns
WHEN NEW.state IN ('failed','cancelled','unknown') AND OLD.state<>NEW.state
BEGIN
 UPDATE turns SET state='blocked' WHERE session=NEW.session AND state='queued' AND
 (OLD.state IN ('running','waiting') OR
 coalesce((SELECT pos FROM lanes WHERE turn=turns.id),id)>coalesce((SELECT pos FROM lanes WHERE turn=NEW.id),NEW.id));
 UPDATE rounds SET state='failed',problem='前序任务未完成，未自动派发。请核对后重新发送。'
 WHERE parent=NEW.session AND anchor>NEW.id AND state='queued';
END;
PRAGMA user_version=13;
