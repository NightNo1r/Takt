// Scheduled entries are identified by their source task and instant across EventKit devices.
use super::{Alarm, Mirror, Reminder, Task};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn remove_open(
    rows: &[&Reminder],
    list: &str,
    native: &impl Fn(&str, Value) -> Result<Value>,
) -> Result<()> {
    for row in rows.iter().filter(|r| !r.is_completed) {
        native("delete", row.signal_target(list))?;
    }
    Ok(())
}

pub(super) fn publish(
    db: &Connection,
    task: &Task,
    list: &str,
    rows: &[&Reminder],
    mirror: &mut Mirror,
    native: &impl Fn(&str, Value) -> Result<Value>,
) -> Result<()> {
    let now = chrono::Utc::now().timestamp();
    let desired = super::super::notifications::cloud_repeats(db, &task.id, now)?;
    let save = |state: &Mirror| -> Result<()> {
        db.execute(
            "UPDATE reminders_mapping SET alarm_snapshot=? WHERE task_id=?",
            params![serde_json::to_string(state)?, task.id],
        )?;
        Ok(())
    };
    // Persist ownership before EventKit writes. A retry can retract a partial batch after a schedule edit.
    let pending: BTreeSet<_> = desired.difference(&mirror.signals).copied().collect();
    if !pending.is_subset(&mirror.publishing) {
        mirror.publishing.extend(pending);
        save(mirror)?;
    }
    let mut existing = BTreeMap::<i64, Vec<&Reminder>>::new();
    for row in rows {
        if let Some(at) = row.signal_at {
            existing.entry(at).or_default().push(row);
        }
    }

    for &at in &desired {
        if let Some(matches) = existing.remove(&at) {
            // Concurrent Macs can publish the same time. Prefer a completed entry, then a stable cloud ID.
            let keep = matches
                .iter()
                .min_by_key(|r| (!r.is_completed, &r.external_id, &r.reminder_id))
                .unwrap();
            for row in matches.iter().filter(|r| !r.is_completed) {
                if row.reminder_id != keep.reminder_id {
                    native("delete", row.signal_target(list))?;
                } else if row.title != task.title {
                    let mut target = row.signal_target(list);
                    target["title"] = json!(task.title);
                    native("rename-signal", target)?;
                }
            }
        } else if !mirror.signals.contains(&at) {
            // A missing entry from an already published schedule was deleted on another device.
            native(
                "create",
                json!({"taskId":task.id, "listId":list, "signalAt":at,
                "title":task.title, "priority":0, "alarms":[Alarm::Absolute { epoch: at }]}),
            )?;
        }
    }
    for (at, rows) in existing {
        // Keep overdue items available to check off. Only retract future times this Mac published.
        if at > now && (mirror.signals.contains(&at) || mirror.publishing.contains(&at)) {
            remove_open(&rows, list, native)?;
        }
    }
    if desired != mirror.signals || !mirror.publishing.is_empty() {
        mirror.signals = desired;
        mirror.publishing.clear();
        save(mirror)?;
    }
    Ok(())
}
