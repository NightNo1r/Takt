-- Proposals stay in the profile until the user applies or dismisses them.
CREATE TABLE board_proposals (
    id TEXT PRIMARY KEY NOT NULL,
    reason TEXT NOT NULL,
    title TEXT NOT NULL,
    payload TEXT NOT NULL,
    created_at TEXT NOT NULL
);
