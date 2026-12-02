use super::*;
use std::path::{Component, Path};

const FLAG: &str = "migration.attachments_extracted";

pub(super) fn migrate(db: &Connection) -> Result<()> {
    if setting(db, FLAG)?.is_some() {
        return Ok(());
    }
    let dir = db
        .path()
        .and_then(|path| Path::new(path).parent())
        .map(|p| p.join("attachments"));
    for task in rows(db, "SELECT id,body FROM tasks WHERE body IS NOT NULL", [])? {
        let Ok(Value::Array(mut blocks)) = serde_json::from_str(string(&task["body"])?) else {
            continue;
        };
        let task = identifier(&task["id"])?;
        if extract(db, task, &mut blocks, dir.as_deref())? {
            let empty = blocks.iter().all(|block| {
                block["type"] == "paragraph"
                    && block["content"].as_array().is_none_or(|a| {
                        a.iter().all(|i| {
                            i["type"] == "text"
                                && i["text"].as_str().is_none_or(|s| s.trim().is_empty())
                        })
                    })
            });
            let body = if empty {
                None
            } else {
                Some(json!(blocks).to_string())
            };
            db.execute("UPDATE tasks SET body=? WHERE id=?", params![body, task])?;
        }
    }
    put_setting(db, FLAG, &now())
}

fn extract(
    db: &Connection,
    task: &str,
    blocks: &mut Vec<Value>,
    directory: Option<&Path>,
) -> Result<bool> {
    let mut changed = false;
    let mut kept = Vec::with_capacity(blocks.len());
    for mut block in blocks.drain(..) {
        if let Some(children) = block.get_mut("children").and_then(Value::as_array_mut) {
            changed |= extract(db, task, children, directory)?;
        }
        let name = block["props"]["url"].as_str().and_then(|s| {
            s.strip_prefix("untask-file://")
                .or_else(|| s.strip_prefix("takt-file://"))
        });
        if matches!(block["type"].as_str(), Some("image" | "file")) {
            if let Some(name) = name.filter(|s| !s.is_empty()) {
                // Only a single file name can point into the attachments directory.
                let path = Path::new(name);
                if path.components().count() == 1
                    && matches!(path.components().next(), Some(Component::Normal(_)))
                {
                    let size = directory
                        .and_then(|d| std::fs::symlink_metadata(d.join(name)).ok())
                        .filter(|m| m.is_file())
                        .map_or(0, |m| m.len());
                    let mime = mime_guess::from_path(name).first_raw();
                    db.execute("INSERT INTO attachments(id,task_id,stored_name,original_name,size,mime_type,created_at)
                        SELECT ?1,?2,?3,?3,?4,?5,?6 WHERE NOT EXISTS(SELECT 1 FROM attachments WHERE task_id=?2 AND stored_name=?3)",
                        params![id(),task,name,size as i64,mime,now()])?;
                    changed = true;
                    continue;
                }
            }
        }
        kept.push(block);
    }
    *blocks = kept;
    Ok(changed)
}
