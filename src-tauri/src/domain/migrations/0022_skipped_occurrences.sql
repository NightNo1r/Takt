-- Keep skipped occurrences in series history without counting them as completed.
ALTER TABLE tasks ADD COLUMN skipped_at TEXT;
