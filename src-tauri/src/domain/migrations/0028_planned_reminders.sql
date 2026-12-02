-- Snapshot the plan along with each reminder generation so later edits preserve its history.
ALTER TABLE reminder_rules ADD COLUMN planned_date TEXT;
DROP TRIGGER task_reminder_insert;
DROP TRIGGER task_reminder_update;
DROP TRIGGER reminder_switch_insert;
DROP TRIGGER reminder_switch_update;
DROP VIEW current_reminder_rules;
CREATE VIEW current_reminder_rules AS
    SELECT id AS task_id, due_date, reminder_offset AS offset, reminder_times AS times,
           reminder_interval_minutes AS minutes, reminder_rules AS specs, planned_date
    FROM tasks
    WHERE deleted_at IS NULL AND coalesce(status,'inbox') NOT IN ('done','cancelled')
      AND (due_date IS NOT NULL OR reminder_interval_minutes IS NOT NULL OR reminder_rules != '[]')
      AND coalesce((SELECT value FROM settings WHERE key='notifications.enabled'),'true') != 'false';

CREATE TRIGGER task_reminder_insert AFTER INSERT ON tasks BEGIN
    INSERT INTO reminder_rules(task_id,due_date,offset,times,minutes,specs,planned_date)
        SELECT * FROM current_reminder_rules WHERE task_id=NEW.id;
END;

-- Task snapshots write every column. Keep the generation through unrelated edits.
CREATE TRIGGER task_reminder_update AFTER UPDATE ON tasks
WHEN OLD.due_date IS NOT NEW.due_date OR OLD.reminder_offset IS NOT NEW.reminder_offset
  OR (OLD.planned_date IS NOT NEW.planned_date AND (NEW.reminder_interval_minutes IS NOT NULL OR EXISTS(
      SELECT 1 FROM json_each(NEW.reminder_rules) WHERE value->>'kind' IN ('planned','interval','daily','weekly','monthly'))))
  OR OLD.reminder_rules IS NOT NEW.reminder_rules
  OR OLD.reminder_times IS NOT NEW.reminder_times OR OLD.reminder_interval_minutes IS NOT NEW.reminder_interval_minutes
  OR (coalesce(OLD.status,'inbox') IN ('done','cancelled')) != (coalesce(NEW.status,'inbox') IN ('done','cancelled'))
  OR OLD.deleted_at IS NOT NEW.deleted_at
BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE task_id=NEW.id AND stopped IS NULL;
    -- Editing another alarm keeps the phase of each continuous, undated interval.
    INSERT INTO reminder_rules(task_id,due_date,offset,times,minutes,specs,planned_date,anchors)
        SELECT current_reminder_rules.*, (
            SELECT json_group_object(duration, coalesce(json_extract(previous.anchors, '$."' || duration || '"'), previous.started))
            FROM (SELECT OLD.reminder_interval_minutes AS duration WHERE OLD.reminder_interval_minutes IS NOT NULL
                  UNION SELECT value->>'minutes' FROM json_each(OLD.reminder_rules) WHERE value->>'kind'='interval')
            JOIN reminder_rules previous ON previous.rowid=(
                SELECT max(rowid) FROM reminder_rules WHERE task_id=OLD.id)
            WHERE OLD.planned_date IS NULL AND NEW.planned_date IS NULL AND OLD.due_date IS NULL AND NEW.due_date IS NULL AND OLD.deleted_at IS NULL
              AND coalesce(OLD.status,'inbox') NOT IN ('done','cancelled')
        ) FROM current_reminder_rules WHERE task_id=NEW.id;
END;

CREATE TRIGGER reminder_switch_insert AFTER INSERT ON settings WHEN NEW.key='notifications.enabled' BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE NEW.value='false' AND stopped IS NULL;
    INSERT OR IGNORE INTO reminder_rules(task_id,due_date,offset,times,minutes,specs,planned_date) SELECT * FROM current_reminder_rules;
END;
CREATE TRIGGER reminder_switch_update AFTER UPDATE ON settings
WHEN NEW.key='notifications.enabled' AND NEW.value IS NOT OLD.value BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE NEW.value='false' AND stopped IS NULL;
    INSERT OR IGNORE INTO reminder_rules(task_id,due_date,offset,times,minutes,specs,planned_date) SELECT * FROM current_reminder_rules;
END;

-- Close only existing cadences whose future phase changes. Keep old signals and receipts addressable.
UPDATE reminder_rules SET stopped=unixepoch() WHERE stopped IS NULL AND task_id IN (
    SELECT task_id FROM current_reminder_rules WHERE planned_date IS NOT NULL AND (minutes IS NOT NULL OR EXISTS(
        SELECT 1 FROM json_each(specs) WHERE value->>'kind' IN ('interval','daily','weekly','monthly')))
);
INSERT OR IGNORE INTO reminder_rules(task_id,due_date,offset,times,minutes,specs,planned_date)
    SELECT * FROM current_reminder_rules;
