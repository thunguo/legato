-- Repository grants are workspace-local. Never persist forge credentials or PTY data.
CREATE TABLE delivery_projects(root TEXT PRIMARY KEY, grants TEXT NOT NULL DEFAULT '{}',forge TEXT);
CREATE TABLE deliveries(id INTEGER PRIMARY KEY,root TEXT NOT NULL,owner INTEGER,op TEXT NOT NULL,summary TEXT NOT NULL,head TEXT,at INTEGER DEFAULT(unixepoch()));
CREATE INDEX delivery_trace ON deliveries(root,head);
CREATE TABLE forge_posts(key TEXT PRIMARY KEY, status TEXT NOT NULL, at INTEGER DEFAULT(unixepoch()));
PRAGMA user_version=10;
