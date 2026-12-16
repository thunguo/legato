-- A saved decision is valid only for the same argv, project, cwd and script inputs.
CREATE TABLE command_grants (
 id INTEGER PRIMARY KEY AUTOINCREMENT, root TEXT NOT NULL, cwd TEXT NOT NULL,
 scope INTEGER NOT NULL, argv TEXT NOT NULL, label TEXT NOT NULL, digest TEXT NOT NULL,
 UNIQUE(root,cwd,scope,argv)
);
CREATE INDEX points_by_turn ON points(turn,id);
CREATE INDEX writes_by_point ON writes(point,id);
CREATE INDEX IF NOT EXISTS events_by_kind ON events(turn,kind,id);
CREATE TABLE checks (turn INTEGER REFERENCES turns, point INTEGER REFERENCES points,
 label TEXT NOT NULL, ok INTEGER NOT NULL);
CREATE INDEX checks_turn ON checks(turn);
CREATE TABLE undone (turn INTEGER REFERENCES turns, root TEXT, path TEXT, part INTEGER,
 PRIMARY KEY(turn,root,path,part));
PRAGMA user_version=12;
