use crate::{field, Profile};
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, params_from_iter, OptionalExtension, Row};
use serde_json::{json, Map, Value};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
const COLUMNS: &str = "id,task_id,stored_name,original_name,size,mime_type,created_at";

pub fn valid_name(name: &str) -> bool {
    // Upstream stores UUID.ext references inside BlockNote documents and task attachments.
    !name.contains(['/', '\\', '\0', ':'])
        && name.len() <= 255
        && Uuid::parse_str(name.split('.').next().unwrap_or("")).is_ok()
}

pub fn file_path(dir: &Path, name: &str) -> Result<PathBuf> {
    ensure!(valid_name(name), "Invalid attachment identifier");
    let path = dir.join("attachments").join(name);
    ensure!(
        fs::symlink_metadata(&path)?.file_type().is_file(),
        "Not an attachment file"
    );
    Ok(path)
}

pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    ensure!(file.metadata()?.len() <= limit, "File exceeds size limit");
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "File exceeds size limit");
    Ok(bytes)
}

fn record(row: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":row.get::<_,String>(0)?,"taskId":row.get::<_,String>(1)?,
        "storedName":row.get::<_,String>(2)?,"originalName":row.get::<_,String>(3)?,
        "size":row.get::<_,i64>(4)?,"mimeType":row.get::<_,Option<String>>(5)?,
        "createdAt":row.get::<_,Option<String>>(6)?}),
    )
}

struct Upload {
    filename: String,
    bytes: Vec<u8>,
    mime: Option<String>,
}

fn from_request(value: &Value) -> Result<Upload> {
    let encoded = field(value, "data")?;
    ensure!(
        encoded.len() as u64 <= MAX_BYTES.div_ceil(3) * 4,
        "File exceeds 50 MiB"
    );
    Ok(Upload {
        filename: field(value, "filename")?.into(),
        bytes: STANDARD.decode(encoded)?,
        mime: value["mimeType"].as_str().map(str::to_owned),
    })
}

fn save(
    profile: &Profile,
    uploads: impl IntoIterator<Item = Result<Upload>>,
    task: Option<&str>,
) -> Result<Vec<Value>> {
    let mut db = profile.connection()?;
    let tx = db.transaction()?;
    let mut created = Vec::new();
    let result = save_into(&tx, &profile.dir, uploads, task, &mut created).and_then(|values| {
        tx.commit()?;
        Ok(values)
    });
    if result.is_err() {
        for path in created {
            let _ = fs::remove_file(path);
        }
    }
    result
}

// The CLI receipt, document link and attachment row must commit in the same transaction.
pub(crate) fn save_cli_upload(
    db: &rusqlite::Connection,
    dir: &Path,
    arg: &Value,
    task: Option<&str>,
    created: &mut Vec<PathBuf>,
) -> Result<Value> {
    Ok(save_into(db, dir, [from_request(arg)], task, created)?.remove(0))
}

fn save_into(
    tx: &rusqlite::Connection,
    dir: &Path,
    uploads: impl IntoIterator<Item = Result<Upload>>,
    task: Option<&str>,
    created: &mut Vec<PathBuf>,
) -> Result<Vec<Value>> {
    if let Some(id) = task {
        ensure!(
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=? AND deleted_at IS NULL)",
                [id],
                |row| row.get::<_, bool>(0)
            )?,
            "Task no longer exists"
        );
    }
    let dir = dir.join("attachments");
    fs::create_dir_all(&dir)?;
    let mut values = Vec::new();
    for upload in uploads {
        let upload = upload?;
        ensure!(
            upload.bytes.len() as u64 <= MAX_BYTES,
            "File exceeds 50 MiB"
        );
        let original = Path::new(&upload.filename)
            .file_name()
            .and_then(|s| s.to_str())
            .context("Missing filename")?;
        let mut name = Uuid::new_v4().to_string();
        if let Some(ext) = Path::new(original).extension().and_then(|e| e.to_str()) {
            if !ext.is_empty() && ext.len() <= 24 && ext.chars().all(char::is_alphanumeric) {
                name.push('.');
                name.push_str(&ext.to_lowercase());
            }
        }
        let path = dir.join(&name);
        let mut output = File::create_new(&path)?;
        created.push(path);
        output.write_all(&upload.bytes)?;
        output.sync_all()?;
        if let Some(task) = task {
            let mime = upload.mime.or_else(|| {
                mime_guess::from_path(original)
                    .first_raw()
                    .map(str::to_owned)
            });
            let sql=format!("INSERT INTO attachments(id,task_id,stored_name,original_name,size,mime_type,created_at) VALUES(?,?,?,?,?,?,?) RETURNING {COLUMNS}");
            let mut value = tx.query_row(
                &sql,
                params![
                    Uuid::new_v4().to_string(),
                    task,
                    name,
                    original,
                    upload.bytes.len() as i64,
                    mime,
                    crate::now()
                ],
                record,
            )?;
            value["exists"] = json!(true);
            values.push(value);
        } else {
            values.push(json!(format!("untask-file://{name}")));
        }
    }
    // Publish directory entries durably before committing their SQLite references.
    File::open(dir)?.sync_all()?;
    Ok(values)
}

pub async fn dispatch(profile: &Profile, channel: &str, args: &[Value]) -> Result<Value> {
    let req = args.first().unwrap_or(&Value::Null);
    match channel {
        "attachment:save" | "attachment:save-for-task" => {
            let task = if channel.ends_with("-for-task") {
                Some(field(req, "taskId")?)
            } else {
                None
            };
            Ok(save(profile, [from_request(req)], task)?.remove(0))
        }
        "attachment:pick-and-save" | "attachment:pick-and-save-for-task" => {
            let task = if channel.ends_with("-for-task") {
                Some(field(req, "taskId")?)
            } else {
                None
            };
            let key = if task.is_some() {
                "attachments"
            } else {
                "urls"
            };
            let Some(paths) = rfd::AsyncFileDialog::new()
                .set_title("Attach files")
                .pick_files()
                .await
            else {
                return Ok(json!({"canceled":true,(key):[]}));
            };
            let uploads = paths.into_iter().map(|file| {
                Ok(Upload {
                    filename: file.file_name(),
                    bytes: read_bounded(file.path(), MAX_BYTES)?,
                    mime: None,
                })
            });
            Ok(json!({"canceled":false,(key):save(profile,uploads,task)?}))
        }
        "attachment:read" | "attachment:open" | "attachment:reveal" | "attachment:delete" => {
            let db = profile.connection()?;
            let name = field(req, "id")?;
            let path = file_path(&profile.dir, name)?;
            match channel {
                "attachment:read" => {
                    let mime = mime_guess::from_path(&path).first_or_octet_stream();
                    Ok(json!(format!(
                        "data:{mime};base64,{}",
                        STANDARD.encode(read_bounded(&path, MAX_BYTES)?)
                    )))
                }
                "attachment:delete" => {
                    fs::remove_file(path)?;
                    Ok(Value::Null)
                }
                _ => {
                    drop(db);
                    crate::desktop::open_file(&path, channel == "attachment:reveal")?;
                    Ok(Value::Null)
                }
            }
        }
        "attachment:list-by-task" => {
            let db = profile.connection()?;
            let mut st=db.prepare(&format!("SELECT {COLUMNS} FROM attachments WHERE task_id=? AND task_id IN (SELECT id FROM tasks WHERE deleted_at IS NULL) ORDER BY created_at,id"))?;
            let mut result = Vec::new();
            for row in st.query_map([field(req, "taskId")?], record)? {
                let mut value = row?;
                value["exists"] =
                    json!(file_path(&profile.dir, field(&value, "storedName")?).is_ok());
                result.push(value);
            }
            Ok(json!(result))
        }
        "attachment:delete-record" => {
            let mut db = profile.connection()?;
            let tx = db.transaction()?;
            let name: Option<String> = tx
                .query_row(
                    "DELETE FROM attachments WHERE id=? RETURNING stored_name",
                    [field(req, "id")?],
                    |r| r.get(0),
                )
                .optional()?;
            tx.commit()?;
            if let Some(path) = name.and_then(|n| file_path(&profile.dir, &n).ok()) {
                fs::remove_file(path)?;
            }
            Ok(Value::Null)
        }
        "attachment:get-counts-by-task-ids" => {
            let ids = req["taskIds"].as_array().context("Expected taskIds")?;
            ensure!(ids.len() <= 32000, "Too many task IDs");
            let mut counts = Map::new();
            if !ids.is_empty() {
                let db = profile.connection()?;
                let marks = vec!["?"; ids.len()].join(",");
                let sql=format!("SELECT a.task_id,count(*) FROM attachments a JOIN tasks t ON t.id=a.task_id WHERE t.deleted_at IS NULL AND a.task_id IN ({marks}) GROUP BY a.task_id");
                let mut st = db.prepare(&sql)?;
                let ids = ids
                    .iter()
                    .map(|v| v.as_str().ok_or_else(|| anyhow!("Invalid task ID")))
                    .collect::<Result<Vec<_>>>()?;
                for row in st.query_map(params_from_iter(ids), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })? {
                    let (id, n) = row?;
                    counts.insert(id, json!(n));
                }
            }
            Ok(json!({"counts":counts}))
        }
        _ => bail!("Unknown attachment operation"),
    }
}

const DAY: u64 = 24 * 60 * 60;
const ORPHAN_GRACE: std::time::Duration = std::time::Duration::from_secs(7 * DAY);
const TRASH_RETENTION: std::time::Duration = std::time::Duration::from_secs(30 * DAY);

pub(crate) fn cleanup(profile: &Profile) -> Result<()> {
    // Cleanup shares the writer lock with attachment edits and backup snapshots.
    let db = profile.connection()?;
    let dir = profile.dir.join("attachments");
    let trash = dir.join(".trash");
    fs::create_dir_all(&trash)?;
    ensure!(
        fs::symlink_metadata(&trash)?.is_dir(),
        "Invalid attachment trash folder"
    );

    // Include soft-deleted documents and undo snapshots so undo can still restore a link.
    let mut referenced = db.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM attachments WHERE stored_name=?1)
        OR EXISTS(SELECT 1 FROM notes WHERE instr(content,?2)>0)
        OR EXISTS(SELECT 1 FROM tasks WHERE instr(body,?2)>0)
        OR EXISTS(SELECT 1 FROM task_events WHERE instr(before,?2)>0 OR instr(after,?2)>0)",
    )?;
    for (folder, retention) in [(&trash, TRASH_RETENTION), (&dir, ORPHAN_GRACE)] {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| valid_name(n)) else {
                continue;
            };
            if !entry.file_type()?.is_file()
                || entry.metadata()?.modified()?.elapsed().unwrap_or_default() < retention
            {
                continue;
            }
            let url = format!("untask-file://{name}");
            let used = referenced.query_row([name, &url], |r| r.get::<_, bool>(0))?;
            if folder == &trash {
                if used && !dir.join(name).exists() {
                    fs::rename(entry.path(), dir.join(name))?;
                }
                if !used {
                    fs::remove_file(entry.path())?;
                }
            } else if !used {
                let target = trash.join(name);
                if !target.exists() {
                    File::open(entry.path())?.set_modified(std::time::SystemTime::now())?;
                    fs::rename(entry.path(), target)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_paths_outside_storage() {
        let id = Uuid::new_v4();
        assert!(valid_name(&format!("{id}.png")));
        assert!(!valid_name("../profile.db"));
        assert!(!valid_name(&format!("{id}/../x")));
    }

    #[test]
    fn batch_rollback_and_embedded_files() {
        let root = tempfile::tempdir().unwrap();
        let profile = Profile::open(root.path().to_path_buf()).unwrap();
        let dir = profile.dir.join("attachments");
        let upload = || {
            Ok(Upload {
                filename: "picture.png".into(),
                bytes: vec![0, 12, 255],
                mime: None,
            })
        };
        let task = crate::domain::dispatch(
            &mut profile.connection().unwrap(),
            "task:create",
            &[json!({"title":"Files"})],
        )
        .unwrap();
        let id = task["id"].as_str().unwrap();
        assert!(save(
            &profile,
            [upload(), Err(anyhow!("unreadable file"))],
            Some(id)
        )
        .is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let record = save(&profile, [upload()], Some(id)).unwrap().remove(0);
        let linked = record["storedName"].as_str().unwrap();
        let prepare = || {
            let url = save(&profile, [upload()], None).unwrap().remove(0);
            let name = url
                .as_str()
                .unwrap()
                .trim_start_matches("untask-file://")
                .to_owned();
            (url, name)
        };
        let (url, inline) = prepare();
        let (_, orphan) = prepare();
        let old = std::time::SystemTime::now() - ORPHAN_GRACE;
        for name in [linked, &inline, &orphan] {
            File::open(dir.join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        profile
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO notes(id,title,content) VALUES ('n','test',?)",
                [json!([{"props":{"url":url}}]).to_string()],
            )
            .unwrap();
        cleanup(&profile).unwrap();
        assert_eq!(
            read_bounded(&file_path(&profile.dir, &inline).unwrap(), MAX_BYTES).unwrap(),
            [0, 12, 255]
        );
        assert!(file_path(&profile.dir, linked).is_ok());
        assert!(!dir.join(&orphan).exists());
        assert!(dir.join(".trash").join(orphan).is_file());
    }
}
