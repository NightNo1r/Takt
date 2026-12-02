CREATE TABLE quick_capture_draft (
    slot INTEGER PRIMARY KEY CHECK (slot = 1),
    id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    draft TEXT NOT NULL
);
CREATE TABLE quick_capture_receipts (
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    task_ids TEXT NOT NULL
);
