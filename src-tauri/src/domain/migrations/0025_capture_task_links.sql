-- Deleting a retained source also deletes its links. Task history and retry receipts stay independent.
CREATE TABLE capture_task_links (
    source_id TEXT NOT NULL REFERENCES capture_history(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL,
    PRIMARY KEY (source_id, task_id)
);
INSERT OR IGNORE INTO capture_task_links(source_id, task_id)
SELECT h.id, j.value FROM capture_history h
JOIN quick_capture_receipts r ON r.id=h.id
JOIN json_each(r.task_ids) j;
