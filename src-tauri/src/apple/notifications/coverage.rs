use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::BTreeSet;

// Match the next occurrence exactly. A later slot or an old generation cannot cover it.
pub(in crate::apple) fn report(db: &Connection, next: &Value, native: &Value) -> Result<Value> {
    let pending = native["pending"].as_array();
    let registered: BTreeSet<_> = pending
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some((
                row["id"].as_str()?,
                row["generation"].as_str()?,
                row["at"].as_i64()?,
            ))
        })
        .collect();
    let enabled = super::setting(db, "notifications.enabled", "true")? != "false";
    let mut tasks = db.prepare("SELECT id,title,reminder_interval_minutes IS NOT NULL OR reminder_rules != '[]'
        OR (due_date IS NOT NULL AND (coalesce(reminder_offset,'at_due') != 'off' OR reminder_times != '[]'))
        FROM tasks WHERE deleted_at IS NULL AND coalesce(status,'inbox') NOT IN ('done','cancelled')
        ORDER BY tasks.[order],rowid")?;
    let tasks = tasks.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, bool>(2)?,
        ))
    })?;
    let mut rows = vec![];
    for task in tasks {
        let (id, title, configured) = task?;
        let at = next[&id]["at"].as_i64();
        let generation = next[&id]["generation"].as_str();
        let state = match (at, generation) {
            _ if !enabled && configured => "disabled",
            (None, _) if !configured => "noRule",
            (None, _) => "noNext",
            (Some(at), Some(generation)) => match native["permission"].as_str() {
                Some("denied" | "undetermined") => "permission",
                Some("granted") if pending.is_some() => {
                    if registered.contains(&(id.as_str(), generation, at)) {
                        "registered"
                    } else {
                        "missing"
                    }
                }
                _ => "unknown",
            },
            _ => "unknown",
        };
        rows.push(
            json!({"taskId":id, "title":title, "state":state, "at":at, "generation":generation}),
        );
    }
    Ok(json!(rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{dispatch, initialize};

    #[test]
    fn coverage_matches_only_the_next_native_signal() {
        let mut db = Connection::open_in_memory().unwrap();
        initialize(&mut db).unwrap();
        let create = |db: &mut Connection, data| {
            dispatch(db, "task:create", &[data]).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let empty = create(&mut db, json!({"title":"None"}));
        let expired = create(&mut db, json!({"title":"Expired","dueDate":"2000-01-01"}));
        let task = create(
            &mut db,
            json!({"title":"Scheduled","reminderIntervalMinutes":10}),
        );
        let closed = create(&mut db, json!({"title":"Closed","status":"done"}));
        let plan = super::super::plan(&db, chrono::Utc::now().timestamp()).unwrap();
        let next = &plan["next"];
        let at = next[&task]["at"].as_i64().unwrap();
        let id = &next[&task]["generation"];
        let read = |system| {
            let rows = report(&db, next, &system).unwrap();
            rows.as_array()
                .unwrap()
                .iter()
                .map(|row| {
                    (
                        row["taskId"].as_str().unwrap().to_owned(),
                        row["state"].as_str().unwrap().to_owned(),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let mut native = json!({"permission":"granted","pending":[
            {"id":task,"generation":"previous","at":at},
            {"id":task,"generation":id,"at":at+600},
            {"id":empty,"generation":id,"at":at}
        ]});
        let rows = read(native.clone());
        assert_eq!(rows[&empty], "noRule");
        assert_eq!(rows[&expired], "noNext");
        assert_eq!(rows[&task], "missing");
        assert!(!rows.contains_key(&closed));
        native["pending"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":task,"generation":id,"at":at}));
        assert_eq!(read(native.clone())[&task], "registered");
        for (permission, state) in [
            ("denied", "permission"),
            ("undetermined", "permission"),
            ("unknown", "unknown"),
            ("unavailable", "unknown"),
        ] {
            native["permission"] = json!(permission);
            assert_eq!(read(native.clone())[&task], state);
        }
        assert_eq!(read(json!({"permission":"granted"}))[&task], "unknown");
    }
}
