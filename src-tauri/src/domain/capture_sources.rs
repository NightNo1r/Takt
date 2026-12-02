use super::*;

pub(crate) const SOURCE_BYTES: usize = 16 * 1024;
const PAGE_SIZE: i64 = 25;

// Read only explicitly retained input. Deleting a task keeps its ID visible without a stale navigation link.
fn records(db: &Connection, id: Option<&str>, before: i64) -> Result<Vec<Value>> {
    let mut statement = db.prepare(
        "SELECT h.rowid,h.id,h.captured_at,h.source,
          (SELECT json_group_array(json_object('id',l.task_id,'title',t.title))
           FROM capture_task_links l LEFT JOIN tasks t ON t.id=l.task_id AND t.deleted_at IS NULL
           WHERE l.source_id=h.id)
         FROM capture_history h WHERE (?1 IS NULL OR h.id=?1) AND h.rowid<?2 ORDER BY h.rowid DESC LIMIT ?3"
    )?;
    let rows = statement.query_map(params![id, before, PAGE_SIZE], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;
    rows.map(|row| {
        let (cursor,id,at,text,tasks) = row?;
        Ok(json!({"cursor":cursor,"id":id,"at":at,"text":text,"tasks":serde_json::from_str::<Value>(&tasks)?}))
    }).collect()
}

pub(crate) fn list(db: &Connection, before: Option<i64>) -> Result<Value> {
    Ok(json!(records(db, None, before.unwrap_or(i64::MAX))?))
}

pub(super) fn get(db: &Connection, id: &str) -> Result<Value> {
    records(db, Some(id), i64::MAX)?
        .pop()
        .ok_or_else(|| anyhow!("Saved source not found"))
}

pub(crate) fn link(db: &Connection, source: &str, tasks: &[String]) -> Result<()> {
    // All callers run in a transaction. The source and every live task must still exist.
    ensure!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM capture_history WHERE id=?)",
            [source],
            |r| r.get::<_, bool>(0)
        )?,
        "Saved source not found"
    );
    for id in tasks {
        ensure!(
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=? AND deleted_at IS NULL)",
                [id],
                |r| r.get::<_, bool>(0)
            )?,
            "Task not found: {id}"
        );
        db.execute(
            "INSERT OR IGNORE INTO capture_task_links(source_id,task_id) VALUES(?,?)",
            params![source, id],
        )?;
    }
    Ok(())
}

pub(crate) fn forget(db: &Connection, source: &str) -> Result<bool> {
    Ok(db.execute("DELETE FROM capture_history WHERE id=?", [source])? != 0)
}

pub(super) fn save(db: &Connection, text: &str) -> Result<Value> {
    ensure!(
        !text.trim().is_empty() && text.len() <= SOURCE_BYTES,
        "Enter a source of up to 16 KiB."
    );
    let id = id();
    let at = chrono::Local::now().to_rfc3339();
    db.execute(
        "INSERT INTO capture_history(id,captured_at,source) VALUES (?,?,?)",
        params![id, at, text],
    )?;
    // Retry receipts contain just this ID so forgetting a source erases its text.
    Ok(json!({"id":id}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn source_batch_links_and_retries() {
        let home = tempdir().unwrap();
        let profile = crate::Profile::open(home.path().to_path_buf()).unwrap();
        let mut db = profile.connection().unwrap();
        let mut call = |cmd, arg: Value, key: Option<&str>| {
            dispatch_cli(&mut db, home.path(), cmd, &[arg], key)
        };
        let original = json!({"text":"Review contracts"});
        let saved = call("cli:capture-save", original.clone(), Some("save")).unwrap();
        assert_eq!(
            saved,
            call("cli:capture-save", original, Some("save")).unwrap()
        );
        let id = saved["id"].clone();
        let batch = json!({"id":id,"operations":[{"op":"add","ref":"p","title":"Review"},
            {"op":"add","parentRef":"p","title":"Read"}]});
        let invalid =
            json!({"id":id,"operations":[{"op":"add","title":"Rolled back"},{"op":"typo"}]});
        assert!(call("cli:capture-apply", invalid, None).is_err());
        assert_eq!(call("task:list", json!({}), None).unwrap(), json!([]));
        let linked = call("cli:capture-apply", batch.clone(), Some("apply")).unwrap();
        assert_eq!(
            linked,
            call("cli:capture-apply", batch.clone(), Some("apply")).unwrap()
        );
        assert!(call("cli:capture-apply", batch, None).is_err());
        let unrelated = call("task:create", json!({"title":"Other"}), None).unwrap();
        assert!(call(
            "cli:capture-link",
            json!({"id":id,"taskIds":[unrelated["id"],"missing"]}),
            None
        )
        .is_err());
        let source = call("cli:capture-get", json!({"id":id}), None).unwrap();
        assert_eq!(source["tasks"].as_array().unwrap().len(), 2);
        let task = linked["taskIds"][0].clone();
        call(
            "cli:capture-link",
            json!({"id":id,"taskIds":[task,task]}),
            Some("repeat-link"),
        )
        .unwrap();
        call("task:delete", linked["taskIds"][1].clone(), None).unwrap();
        let page = call("cli:capture-list", json!({}), None).unwrap();
        assert!(page[0]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["title"].is_null()));
        assert_eq!(
            call(
                "cli:capture-list",
                json!({"cursor":page[0]["cursor"]}),
                None
            )
            .unwrap(),
            json!([])
        );
        db.execute("DELETE FROM capture_history", []).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM capture_task_links", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        let retained: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM cli_receipts WHERE result LIKE '%Review contracts%')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!retained);
    }
}
