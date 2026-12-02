CREATE TABLE calendar_links (
    task_id TEXT PRIMARY KEY,
    event_id TEXT UNIQUE,
    external_id TEXT,
    baseline TEXT NOT NULL
);
