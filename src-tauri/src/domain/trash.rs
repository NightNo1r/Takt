use super::*;

pub(super) fn mark(db: &Connection, task_id: &str) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO task_trash(task_id) VALUES (?)",
        [task_id],
    )?;
    Ok(())
}

pub(super) fn list(db: &Connection) -> Result<Value> {
    // Limit the projection to information needed to identify and select deleted tasks.
    Ok(json!(rows(
        db,
        "SELECT t.id,t.title,t.parent_id,t.deleted_at FROM task_trash b
        JOIN tasks t ON t.id=b.task_id WHERE t.deleted_at IS NOT NULL
        ORDER BY t.deleted_at DESC,t.rowid DESC",
        []
    )?))
}

pub(super) fn restore(db: &Connection, arg: &Value, source: Source) -> Result<Value> {
    let ids = arg["ids"]
        .as_array()
        .ok_or_else(|| anyhow!("Expected task IDs."))?;
    ensure!(!ids.is_empty(), "Select a task to restore.");
    for id in ids {
        identifier(id)?;
    }
    // Restore ancestors first. A selected child must have a visible top-level parent afterwards.
    let selected = rows(
        db,
        "SELECT t.* FROM tasks t JOIN task_trash b ON b.task_id=t.id
        WHERE t.id IN (SELECT value FROM json_each(?)) AND t.deleted_at IS NOT NULL
        ORDER BY t.parent_id IS NOT NULL,t.rowid",
        [arg["ids"].to_string()],
    )?;
    ensure!(
        selected.len() == ids.len(),
        "Selection contains a duplicate or a task no longer in Trash."
    );
    let mut events = Vec::new();
    for before in selected {
        let id = identifier(&before["id"])?;
        let restored = db.query_row("UPDATE tasks SET deleted_at=NULL, parent_id=(
            SELECT p.id FROM tasks p WHERE p.id=tasks.parent_id AND p.deleted_at IS NULL AND p.parent_id IS NULL
        ) WHERE id=? RETURNING *",
            [id], row_json).map_err(|error| {
                if error.sqlite_error().is_some_and(|e| e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE) {
                    return anyhow!("This series already has an open occurrence. Resolve it before restoring this task.");
                }
                anyhow!(error)
            })?;
        events.push(history::log(db, "restore", source, &before, &restored)?);
    }
    history::push(db, source, &events)?;
    Ok(json!({"changed":events.len()}))
}
