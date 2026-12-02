ALTER TABLE tasks ADD COLUMN reminder_interval_minutes INTEGER
    CHECK(reminder_interval_minutes BETWEEN 1 AND 10080);

-- Keep a rule's active window so a restart can count elapsed slots without replaying banners.
CREATE TABLE reminder_rules (
    id TEXT PRIMARY KEY NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    started INTEGER NOT NULL DEFAULT (unixepoch()),
    stopped INTEGER,
    due_date TEXT,
    offset TEXT,
    times TEXT NOT NULL,
    minutes INTEGER CHECK(minutes BETWEEN 1 AND 10080)
);
CREATE UNIQUE INDEX reminder_rule_active ON reminder_rules(task_id) WHERE stopped IS NULL;

-- One receipt per effective fire time merges coincident reminders for the same task.
CREATE TABLE reminder_receipts (
    rule_id TEXT NOT NULL REFERENCES reminder_rules(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    action TEXT,
    snooze_until INTEGER,
    PRIMARY KEY(rule_id, at)
);

CREATE VIEW current_reminder_rules AS
    SELECT id AS task_id, due_date, reminder_offset AS offset, reminder_times AS times,
           reminder_interval_minutes AS minutes
    FROM tasks
    WHERE deleted_at IS NULL AND coalesce(status,'inbox') NOT IN ('done','cancelled')
      AND (due_date IS NOT NULL OR reminder_interval_minutes IS NOT NULL)
      AND coalesce((SELECT value FROM settings WHERE key='notifications.enabled'),'true') != 'false';

INSERT INTO reminder_rules(task_id,due_date,offset,times,minutes) SELECT * FROM current_reminder_rules;
CREATE TRIGGER task_reminder_insert AFTER INSERT ON tasks BEGIN
    INSERT INTO reminder_rules(task_id,due_date,offset,times,minutes)
        SELECT * FROM current_reminder_rules WHERE task_id=NEW.id;
END;

-- Task snapshots write every column. Keep the generation through unrelated edits.
CREATE TRIGGER task_reminder_update AFTER UPDATE ON tasks
WHEN OLD.due_date IS NOT NEW.due_date OR OLD.reminder_offset IS NOT NEW.reminder_offset
  OR OLD.reminder_times IS NOT NEW.reminder_times OR OLD.reminder_interval_minutes IS NOT NEW.reminder_interval_minutes
  OR (coalesce(OLD.status,'inbox') IN ('done','cancelled')) != (coalesce(NEW.status,'inbox') IN ('done','cancelled'))
  OR OLD.deleted_at IS NOT NEW.deleted_at
BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE task_id=NEW.id AND stopped IS NULL;
    INSERT INTO reminder_rules(task_id,due_date,offset,times,minutes)
        SELECT * FROM current_reminder_rules WHERE task_id=NEW.id;
END;

CREATE TRIGGER reminder_switch_insert AFTER INSERT ON settings WHEN NEW.key='notifications.enabled' BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE NEW.value='false' AND stopped IS NULL;
    INSERT OR IGNORE INTO reminder_rules(task_id,due_date,offset,times,minutes) SELECT * FROM current_reminder_rules;
END;
CREATE TRIGGER reminder_switch_update AFTER UPDATE ON settings
WHEN NEW.key='notifications.enabled' AND NEW.value IS NOT OLD.value BEGIN
    UPDATE reminder_rules SET stopped=unixepoch() WHERE NEW.value='false' AND stopped IS NULL;
    INSERT OR IGNORE INTO reminder_rules(task_id,due_date,offset,times,minutes) SELECT * FROM current_reminder_rules;
END;
