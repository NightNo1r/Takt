-- Keep the optional source separate from permanent idempotency receipts so it can be erased.
CREATE TABLE capture_history (
    id TEXT PRIMARY KEY NOT NULL,
    captured_at TEXT NOT NULL,
    source TEXT NOT NULL
);
