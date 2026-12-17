CREATE TABLE IF NOT EXISTS delivery_profiles(root TEXT PRIMARY KEY, rev INTEGER NOT NULL, doc TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS delivery_plans(turn INTEGER PRIMARY KEY REFERENCES turns, goal INTEGER NOT NULL REFERENCES goals, doc TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS delivery_results(turn INTEGER REFERENCES turns, anchor INTEGER REFERENCES outcomes, item TEXT, point INTEGER, meta TEXT, receipt TEXT, PRIMARY KEY(turn,anchor,item));
CREATE INDEX IF NOT EXISTS delivery_by_target ON delivery_results(anchor,turn);
PRAGMA user_version=18;
