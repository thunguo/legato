ALTER TABLE memories RENAME TO old_memories;
CREATE TABLE memories(
 id INTEGER PRIMARY KEY,scope TEXT NOT NULL CHECK(scope IN ('user','workspace','project','session','instruction')),
 root TEXT NOT NULL,owner INTEGER NOT NULL,body TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('pending','active','deleted')),rev INTEGER NOT NULL DEFAULT 1,
 source TEXT NOT NULL,previous TEXT,updated INTEGER NOT NULL DEFAULT(unixepoch()));
INSERT INTO memories SELECT * FROM old_memories;
DROP TABLE old_memories;
CREATE INDEX memory_scope ON memories(scope,root,owner,state);
CREATE UNIQUE INDEX project_rule ON memories(root) WHERE scope='instruction' AND state='active';
CREATE TABLE shares(memory INTEGER REFERENCES memories,space TEXT,PRIMARY KEY(memory,space));
CREATE TABLE places(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE);
INSERT INTO places VALUES('default','个人');
CREATE TABLE desk(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE projects(session INTEGER REFERENCES sessions,cwd TEXT NOT NULL,PRIMARY KEY(session,cwd));
CREATE TABLE branches(session INTEGER PRIMARY KEY REFERENCES sessions,parent INTEGER REFERENCES sessions,seq INTEGER,kind TEXT,point INTEGER);
CREATE TABLE versions(id INTEGER PRIMARY KEY,body TEXT UNIQUE);
CREATE TABLE points(id INTEGER PRIMARY KEY,session INTEGER REFERENCES sessions,seq INTEGER,title TEXT,kind TEXT,at INTEGER DEFAULT(unixepoch()),turn INTEGER,roots TEXT,skipped INTEGER);
CREATE TABLE recorded(point INTEGER REFERENCES points,root TEXT,path TEXT,version INTEGER REFERENCES versions,mode INTEGER,PRIMARY KEY(point,root,path));
CREATE TABLE writes(id INTEGER PRIMARY KEY,root TEXT,path TEXT,prior INTEGER,after INTEGER,point INTEGER REFERENCES points);
CREATE INDEX write_history ON writes(root,path,id);
CREATE TABLE consultations(session INTEGER PRIMARY KEY REFERENCES sessions,question INTEGER REFERENCES questions,turn INTEGER REFERENCES turns,ask TEXT);
-- The global message clock prevents a newer session constraint from leaking
-- into a branch taken at an older message.
CREATE TABLE memory_start(memory INTEGER PRIMARY KEY REFERENCES memories, after_seq INTEGER NOT NULL);
INSERT INTO memory_start SELECT id,coalesce(json_extract(source,'$.seq'),
 (SELECT max(seq) FROM messages WHERE turn=json_extract(memories.source,'$.turn')),
 (SELECT max(seq) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=memories.owner),0)
 FROM memories WHERE scope='session';
CREATE TRIGGER start_constraint AFTER INSERT ON memories WHEN NEW.scope='session'
BEGIN INSERT INTO memory_start VALUES(NEW.id,coalesce((SELECT max(seq) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=NEW.owner),0)); END;
CREATE TRIGGER revise_constraint AFTER UPDATE OF body ON memories WHEN NEW.scope='session' AND NEW.body!=OLD.body
BEGIN UPDATE memory_start SET after_seq=coalesce((SELECT max(seq) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=NEW.owner),0) WHERE memory=NEW.id; END;
PRAGMA user_version=8;
