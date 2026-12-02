-- Preserve receipt IDs and the previously effective alarm when upgrading existing rows.
DROP TRIGGER task_reminder_insert;
DROP TRIGGER task_reminder_update;
DROP TRIGGER reminder_switch_insert;
DROP TRIGGER reminder_switch_update;
DROP VIEW current_reminder_rules;
ALTER TABLE tasks ADD COLUMN reminder_rules TEXT NOT NULL DEFAULT '[]';
ALTER TABLE reminder_rules ADD COLUMN specs TEXT NOT NULL DEFAULT '[]';
ALTER TABLE reminders_mapping ADD COLUMN alarm_snapshot TEXT;
ALTER TABLE reminder_receipts ADD COLUMN observed INTEGER NOT NULL DEFAULT 1;
ALTER TABLE reminder_rules ADD COLUMN anchors TEXT NOT NULL DEFAULT '{}';
UPDATE tasks SET reminder_offset='off' WHERE reminder_times != '[]';
UPDATE reminder_rules SET offset='off' WHERE times != '[]';
UPDATE task_events SET before=json_set(before,'$.reminderOffset','off')
    WHERE json_valid(before) AND json_array_length(before,'$.reminderTimes') > 0;
UPDATE task_events SET after=json_set(after,'$.reminderOffset','off')
    WHERE json_valid(after) AND json_array_length(after,'$.reminderTimes') > 0;

CREATE VIEW current_reminder_rules AS
    SELECT id AS task_id, due_date, reminder_offset AS offset, reminder_times AS times,
           reminder_interval_minutes AS minutes, reminder_rules AS specs
    FROM tasks
    WHERE deleted_at IS NULL AND coalesce(status,'inbox') NOT IN ('done','cancelled')
      AND (due_date IS NOT NULL OR reminder_interval_minutes IS NOT NULL OR reminder_rules != '[]')
      AND coalesce((SELECT value FROM settings WHERE key='notifications.enabled'),'true') != 'false';

CREATE TRIGGER task_reminder_insert AFTER INSERT ON tasks BEGIN
    INSERT INTO reminder_rules(task_id,due_date,offset,times,minutes,specs)
        SELECT * FROM current_reminder_rules WHERE task_id=NEW.id;
END;

-- Task snapshots write every column. Keep the generation through unrelated edits.
CREATE TRIGGER task_reminder_update AFTER UPDATE ON tasks
WHEN OLD.due_date IS NOT NEW.due_date OR OLD.reminder_offset IS NOT NEW.reminder_offset
  OR OLD.reminder_rules IS NOT NEW.reminder_rules
  OR OLD.reminder_times IS NOT NEW.reminder_times OR OLD.reminder_interval_minutes IS NOT NEW.reminder_interval_minutes
  OR (coalesce(OLD.status,'inbox') IN ('done','cancelled')) != (coalesce(NEW.status,'inbox') IN ('done','cancelled'))
  OR OLD.deleted_at IS NOT NEW.deleted_at
BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE task_id=NEW.id AND stopped IS NULL;
    -- Editing another alarm keeps the phase of each continuous, undated interval.
    INSERT INTO reminder_rules(task_id,due_date,offset,times,minutes,specs,anchors)
        SELECT current_reminder_rules.*, (
            SELECT json_group_object(duration, coalesce(json_extract(previous.anchors, '$."' || duration || '"'), previous.started))
            FROM (SELECT OLD.reminder_interval_minutes AS duration WHERE OLD.reminder_interval_minutes IS NOT NULL
                  UNION SELECT value->>'minutes' FROM json_each(OLD.reminder_rules) WHERE value->>'kind'='interval')
            JOIN reminder_rules previous ON previous.rowid=(
                SELECT max(rowid) FROM reminder_rules WHERE task_id=OLD.id)
            WHERE OLD.due_date IS NULL AND NEW.due_date IS NULL AND OLD.deleted_at IS NULL
              AND coalesce(OLD.status,'inbox') NOT IN ('done','cancelled')
        ) FROM current_reminder_rules WHERE task_id=NEW.id;
END;

CREATE TRIGGER reminder_switch_insert AFTER INSERT ON settings WHEN NEW.key='notifications.enabled' BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE NEW.value='false' AND stopped IS NULL;
    INSERT OR IGNORE INTO reminder_rules(task_id,due_date,offset,times,minutes,specs) SELECT * FROM current_reminder_rules;
END;
CREATE TRIGGER reminder_switch_update AFTER UPDATE ON settings
WHEN NEW.key='notifications.enabled' AND NEW.value IS NOT OLD.value BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE NEW.value='false' AND stopped IS NULL;
    INSERT OR IGNORE INTO reminder_rules(task_id,due_date,offset,times,minutes,specs) SELECT * FROM current_reminder_rules;
END;
