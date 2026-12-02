ALTER TABLE tasks ADD COLUMN planned_date TEXT;
ALTER TABLE tasks ADD COLUMN recurrence_previous_id TEXT;
ALTER TABLE tasks ADD COLUMN recurrence_slot TEXT;

-- Retain pre-existing duplicate tasks and their contents. Only one continues each series.
WITH duplicates AS (
  SELECT id, row_number() OVER (
    PARTITION BY coalesce(recurrence_source_id, id)
    ORDER BY created_at DESC, rowid DESC
  ) AS member FROM tasks
  WHERE deleted_at IS NULL AND (recurrence IS NOT NULL OR recurrence_source_id IS NOT NULL)
    AND coalesce(status, 'inbox') NOT IN ('done', 'cancelled')
)
UPDATE tasks SET recurrence = NULL, recurrence_source_id = NULL
WHERE id IN (SELECT id FROM duplicates WHERE member > 1);

CREATE UNIQUE INDEX tasks_one_open_in_series ON tasks(coalesce(recurrence_source_id, id))
WHERE deleted_at IS NULL AND (recurrence IS NOT NULL OR recurrence_source_id IS NOT NULL)
  AND coalesce(status, 'inbox') NOT IN ('done', 'cancelled');

-- Keep a compound assistant action reversible from any of its action cards.
ALTER TABLE task_events ADD COLUMN action_group TEXT;
CREATE INDEX task_events_action_group_idx ON task_events(action_group) WHERE action_group IS NOT NULL;
