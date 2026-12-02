-- Bind a CLI retry to its original clock and committed result in this profile.
CREATE TABLE cli_receipts (
    request_id TEXT PRIMARY KEY NOT NULL,
    anchor TEXT NOT NULL,
    digest TEXT,
    result TEXT
);
