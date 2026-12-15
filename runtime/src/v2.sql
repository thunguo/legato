CREATE TABLE IF NOT EXISTS run_options (
  turn INTEGER PRIMARY KEY REFERENCES turns, settings TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_defaults (
  cwd TEXT PRIMARY KEY, access TEXT NOT NULL CHECK (access IN ('read','ask','auto'))
);
CREATE TABLE IF NOT EXISTS archived (
  session INTEGER PRIMARY KEY REFERENCES sessions
);
PRAGMA user_version=2;
