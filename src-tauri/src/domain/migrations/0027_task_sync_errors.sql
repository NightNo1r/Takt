-- Keep task-specific sync failures until that task reconciles successfully.
CREATE TABLE apple_task_sync_errors (
    service TEXT NOT NULL,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    message TEXT NOT NULL,
    PRIMARY KEY (service, task_id)
);

-- Older profiles created this baseline lazily on the first Reminders sync.
CREATE TABLE IF NOT EXISTS takt_reminders_revisions (
    task_id TEXT PRIMARY KEY REFERENCES reminders_mapping(task_id) ON DELETE CASCADE,
    revision TEXT NOT NULL
);
