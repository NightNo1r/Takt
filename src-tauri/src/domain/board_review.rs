use super::*;

const LIMIT: usize = 100;

fn snapshot(db: &Connection) -> Result<Value> {
    // Limit both scope and size of the data a weekly review can disclose.
    let mut statement = db.prepare(
        "SELECT id FROM tasks WHERE deleted_at IS NULL
        AND coalesce(status,'inbox') NOT IN ('done','cancelled')
        ORDER BY due_date IS NULL, due_date, created_at DESC, id LIMIT ?",
    )?;
    let ids = statement.query_map([LIMIT as i64], |r| r.get::<_, String>(0))?;
    let mut items = Vec::new();
    for id in ids {
        let task = tasks::get(db, &id?)?;
        items.push(json!({"id":task["id"], "revision":revision(db,&task)?,
            "title":string(&task["title"])?.chars().take(512).collect::<String>(),
            "status":task["status"],"priority":task["priority"],"dueDate":task["dueDate"],"plannedDate":task["plannedDate"]}));
    }
    Ok(json!(items))
}

fn get(db: &Connection, id: &str) -> Result<Value> {
    let (reason, title, payload, created): (String, String, String, String) = db.query_row(
        "SELECT reason,title,payload,created_at FROM board_proposals WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    Ok(
        json!({"id":id,"reason":reason,"title":title,"operation":serde_json::from_str::<Value>(&payload)?,"createdAt":created}),
    )
}

fn submit(db: &Connection, proposals: &Value) -> Result<Value> {
    let items = proposals
        .as_array()
        .ok_or_else(|| anyhow!("Expected an array of proposals"))?;
    ensure!(
        (1..=LIMIT).contains(&items.len()),
        "Submit 1 to 100 proposals"
    );
    let mut result = Vec::new();
    for item in items {
        let reason = identifier(&item["reason"])?;
        ensure!(
            reason.chars().count() <= 1000,
            "Reason exceeds 1000 characters"
        );
        let operation = &item["operation"];
        let fields = operation
            .as_object()
            .ok_or_else(|| anyhow!("Expected a task operation"))?;
        ensure!(
            fields.keys().all(|k| matches!(
                k.as_str(),
                "op" | "id"
                    | "ifRevision"
                    | "title"
                    | "priority"
                    | "status"
                    | "dueDate"
                    | "plannedDate"
                    | "today"
                    | "reminderIntervalMinutes"
                    | "reminderRules"
                    | "reminderOffset"
                    | "reminderTimes"
            )),
            "Unsupported review field"
        );
        let title = match string(&operation["op"])? {
            "add" => string(&operation["title"])?.to_owned(),
            "update" | "move" => {
                let task = tasks::get(db, identifier(&operation["id"])?)?;
                identifier(&operation["ifRevision"])?;
                string(&task["title"])?.to_owned()
            }
            _ => bail!("A proposal must add, update or move a task"),
        };
        // Exercise the real validation without persisting previews or their undo history.
        db.execute_batch("SAVEPOINT proposal_preview")?;
        let preview = batch(db, &json!([operation]));
        db.execute_batch("ROLLBACK TO proposal_preview; RELEASE proposal_preview")?;
        preview?;
        let id = id();
        db.execute(
            "INSERT INTO board_proposals(id,reason,title,payload,created_at) VALUES (?,?,?,?,?)",
            params![id, reason, title, operation.to_string(), now()],
        )?;
        result.push(get(db, &id)?);
    }
    Ok(json!(result))
}

pub(super) fn command(db: &Connection, channel: &str, arg: &Value) -> Result<Value> {
    match channel {
        "review:snapshot" => snapshot(db),
        "review:submit" => submit(db, arg),
        "review:get" => get(db, identifier(arg)?),
        "review:list" => {
            let mut query =
                db.prepare("SELECT id FROM board_proposals ORDER BY created_at DESC,rowid")?;
            let ids = query.query_map([], |r| r.get::<_, String>(0))?;
            Ok(json!(ids
                .map(|id| get(db, &id?))
                .collect::<Result<Vec<_>>>()?))
        }
        "review:apply" | "review:dismiss" => {
            let ids: Vec<String> = serde_json::from_value(arg.clone())?;
            ensure!(
                !ids.is_empty() && ids.len() <= LIMIT,
                "Select 1 to 100 proposals"
            );
            let mut operations = Vec::new();
            for id in &ids {
                let proposal = get(db, id)?;
                operations.push(proposal["operation"].clone());
                db.execute("DELETE FROM board_proposals WHERE id=?", [id])?;
            }
            // The caller's transaction restores all proposals on a failed or stale batch.
            if channel == "review:apply" {
                return batch(db, &json!(operations));
            }
            Ok(json!({"dismissed":ids}))
        }
        _ => bail!("Unknown review command"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proposals_stay_pending_until_confirmed() {
        let temp = tempfile::tempdir().unwrap();
        let profile = crate::Profile::open(temp.path().into()).unwrap();
        let mut db = profile.connection().unwrap();
        let mut call = |ch, arg, key| dispatch(&mut db, &profile.dir, ch, &[arg], key);
        let task = call("task:create", json!({"title":"Due soon"}), None).unwrap();
        let proposals = json!([
            {"reason":"Follow up","operation":{"op":"add","title":"Phone"}},
            {"reason":"Waiting for reply","operation":{"op":"move","id":task["id"],"ifRevision":task["revision"],"status":"waiting"}}
        ]);
        let queue = call("review:submit", proposals.clone(), Some("submit")).unwrap();
        assert_eq!(
            queue,
            call("review:submit", proposals, Some("submit")).unwrap()
        );
        assert_eq!(
            call("review:snapshot", Value::Null, None)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        call(
            "task:update",
            json!({"id":task["id"],"title":"Renamed"}),
            None,
        )
        .unwrap();
        assert!(call(
            "review:apply",
            json!([queue[0]["id"], queue[1]["id"]]),
            None
        )
        .is_err());
        assert_eq!(
            call("review:list", Value::Null, None)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let ids = json!([queue[0]["id"]]);
        let result = call("review:apply", ids.clone(), Some("apply")).unwrap();
        assert_eq!(result, call("review:apply", ids, Some("apply")).unwrap());
        call("review:dismiss", json!([queue[1]["id"]]), None).unwrap();
        assert_eq!(call("review:list", Value::Null, None).unwrap(), json!([]));
        call("task:undo-last-user-action", Value::Null, None).unwrap();
        assert_eq!(
            call("review:snapshot", Value::Null, None)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}
