-- A missing zone preserves the local-clock behavior of existing series.
ALTER TABLE tasks ADD COLUMN recurrence_zone TEXT;

-- Trace adjacent complete/skip + create events. A missing event or an intervening
-- edit breaks the chain. Only an untouched, open leaf can be reattached.
CREATE TEMP TABLE takt_parent_repairs AS
WITH RECURSIVE generated AS (
    SELECT t.id, prev.task_id AS predecessor, json_extract(prev.after,'$.parentId') AS parent,
           created.rowid AS creation, created.after AS snapshot
    FROM tasks t JOIN task_events created ON created.task_id=t.id AND created.action='create'
    JOIN task_events prev ON prev.rowid=created.rowid-1 AND prev.action IN ('complete','skip')
    WHERE t.deleted_at IS NULL AND t.parent_id IS NULL AND t.recurrence_previous_id=prev.task_id
      AND json_valid(prev.after) AND json_valid(created.after)
      AND json_extract(created.after,'$.recurrencePreviousId')=prev.task_id
      AND json_type(created.after,'$.parentId')='null'
      AND t.recurrence_source_id=coalesce(json_extract(prev.after,'$.recurrenceSourceId'),prev.task_id)
      AND NOT EXISTS (SELECT 1 FROM task_events e WHERE e.task_id=t.id AND e.rowid>created.rowid
                      AND e.action NOT IN ('complete','skip'))
), lineage(id,parent,creation) AS (
    SELECT id,parent,creation FROM generated WHERE parent IS NOT NULL
    UNION ALL
    SELECT g.id,l.parent,g.creation FROM generated g JOIN lineage l ON l.id=g.predecessor
    WHERE g.parent IS NULL AND g.creation>l.creation
)
SELECT l.id,l.parent,g.snapshot FROM lineage l JOIN generated g ON g.creation=l.creation
JOIN tasks p ON p.id=l.parent AND p.parent_id IS NULL AND p.deleted_at IS NULL
WHERE coalesce(p.status,'inbox') NOT IN ('done','cancelled')
  AND NOT EXISTS (SELECT 1 FROM task_events e WHERE e.task_id=l.id AND e.rowid>l.creation)
  AND NOT EXISTS (SELECT 1 FROM tasks child WHERE child.parent_id=l.id AND child.deleted_at IS NULL)
  AND EXISTS (SELECT 1 FROM tasks t WHERE t.id=l.id AND coalesce(t.status,'inbox') NOT IN ('done','cancelled'));

-- Preserve the original audit entry. The repair supplies the baseline for guarded undo.
UPDATE tasks AS t SET parent_id=r.parent FROM takt_parent_repairs r WHERE t.id=r.id;
INSERT INTO task_events(id,task_id,action,before,after,source,created_at)
SELECT 'series-parent-repair:' || id,id,'move',snapshot,json_set(snapshot,'$.parentId',parent),
       'migration',strftime('%Y-%m-%dT%H:%M:%fZ','now') FROM takt_parent_repairs;
DROP TABLE takt_parent_repairs;
