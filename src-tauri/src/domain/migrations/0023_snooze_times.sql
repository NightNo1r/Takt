-- Page deferred reminders by their new fire time without scanning earlier receipts.
CREATE INDEX reminder_snooze_times ON reminder_receipts(rule_id, snooze_until)
    WHERE snooze_until IS NOT NULL;
