-- Explicit deletions can be recovered independently of the shorter Undo stack.
CREATE TABLE task_trash (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE
);

-- Earlier versions also used deletion timestamps for Undo and for retracted series slots.
INSERT INTO task_trash(task_id)
SELECT t.id FROM tasks t
WHERE t.deleted_at IS NOT NULL AND coalesce((
    SELECT (e.action = 'delete' OR (t.status IN ('done','cancelled') AND e.action IN ('complete','cancel','move','update'))) AND NOT EXISTS (
        SELECT 1 FROM task_events p WHERE p.action_group = e.action_group
        AND p.task_id = t.recurrence_previous_id AND p.action IN ('move','update')
    )
    FROM task_events e WHERE e.task_id = t.id AND e.source != 'undo'
    ORDER BY e.rowid DESC LIMIT 1
), 1);

CREATE TRIGGER task_leaves_trash AFTER UPDATE OF deleted_at ON tasks
WHEN OLD.deleted_at IS NOT NULL AND NEW.deleted_at IS NULL BEGIN
    DELETE FROM task_trash WHERE task_id = NEW.id;
END;
