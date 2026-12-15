-- Material snapshots belong to a single workspace. Content is immutable.
CREATE TABLE citations(id INTEGER PRIMARY KEY,source TEXT NOT NULL,scope TEXT NOT NULL,
 title TEXT NOT NULL,version INTEGER NOT NULL REFERENCES versions,rev TEXT NOT NULL);
CREATE TABLE review_rules(root TEXT PRIMARY KEY,rev INTEGER NOT NULL,spec TEXT NOT NULL);
CREATE TABLE reviews(id INTEGER PRIMARY KEY,owner INTEGER REFERENCES sessions,origin INTEGER UNIQUE REFERENCES turns,
 root TEXT NOT NULL,rev INTEGER NOT NULL,state TEXT NOT NULL,doc TEXT NOT NULL);
CREATE INDEX review_queue ON reviews(state,owner);
CREATE TABLE review_jobs(session INTEGER PRIMARY KEY REFERENCES sessions,review INTEGER REFERENCES reviews,
 owner INTEGER REFERENCES sessions,turn INTEGER UNIQUE REFERENCES turns,stage TEXT NOT NULL);
PRAGMA user_version=9;
