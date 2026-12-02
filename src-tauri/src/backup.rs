use crate::{field, files, profile, Profile};
use anyhow::{anyhow, bail, ensure, Context, Result};
use chrono::{DateTime, Utc};
use ring::{aead, pbkdf2};
use rusqlite::{
    backup::Backup, params, params_from_iter, Connection, OpenFlags, OptionalExtension,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tempfile::{NamedTempFile, TempDir};
use uuid::Uuid;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::migrations as schema;
#[cfg(test)]
mod tests;

const ARCHIVE_EXT: &str = "untaskbackup";
const ARCHIVE_DB: &str = "untask.db";
const MANIFEST: &str = "manifest.json";
const MAX_LOCAL: usize = 30;
const MAX_DB: u64 = 512 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 4 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 8192;
const MAX_MANIFEST: u64 = 64 * 1024;
const JOB_TIMEOUT: Duration = Duration::from_secs(120);
const LAST_RUN: &str = "backup.last_run_at";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: u32,
    app_version: String,
    created_at: String,
    task_count: u64,
    note_count: u64,
    attachment_count: u64,
    db_size_bytes: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    destination: String,
    frequency: String,
    retention: usize,
    last_run_at: Option<String>,
}

fn read_settings(p: &Profile) -> Result<Settings> {
    Ok(Settings {
        destination: p.setting("backup.destination")?.unwrap_or_default(),
        frequency: p
            .setting("backup.frequency")?
            .unwrap_or_else(|| "daily".into()),
        retention: p
            .setting("backup.retention")?
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(10)
            .clamp(1, 50),
        last_run_at: p.setting(LAST_RUN)?,
    })
}

fn local_dir(p: &Profile) -> Result<PathBuf> {
    let d = p.root.join("backups");
    fs::create_dir_all(&d)?;
    ensure!(
        fs::symlink_metadata(&d)?.is_dir(),
        "Invalid internal backup folder"
    );
    Ok(d)
}

fn set_settings(p: &Profile, req: &Value) -> Result<Value> {
    let folder = field(req, "destination")?.trim();
    let frequency = field(req, "frequency")?;
    ensure!(
        matches!(frequency, "hourly" | "daily" | "weekly"),
        "Unknown backup frequency"
    );
    let retention = req["retention"]
        .as_u64()
        .filter(|n| (1..=50).contains(n))
        .context("Retention must be between 1 and 50")?;
    let old = read_settings(p)?;
    let dest = if folder.is_empty() {
        String::new()
    } else {
        let dir = Path::new(folder).canonicalize()?;
        ensure!(dir.is_dir(), "Backup destination must be a folder");
        ensure!(
            dir == Path::new(&old.destination) || p.picked(&dir)?,
            "Choose the backup destination with the folder picker"
        );
        ensure!(
            !dir.starts_with(&p.root) || dir == local_dir(p)?,
            "Choose a folder outside the active profile"
        );
        dir.to_str().context("Unsupported destination")?.into()
    };
    let mut db = p.connection()?;
    let tx = db.transaction()?;
    profile::put(&tx, "backup.destination", &dest)?;
    profile::put(&tx, "backup.frequency", frequency)?;
    profile::put(&tx, "backup.retention", &retention.to_string())?;
    tx.commit()?;
    drop(db);
    p.backup_changed.notify_one();
    Ok(json!(read_settings(p)?))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Local,
    Safety,
    Offsite,
}

fn backup_name(kind: Kind) -> String {
    // Milliseconds and a suffix keep simultaneous requests from replacing one another.
    let stamp = Utc::now().format("%Y-%m-%dT%H-%M-%S-%3fZ");
    let unique = Uuid::new_v4().simple();
    match kind {
        Kind::Local => format!("takt-backup-{stamp}-{unique}.db"),
        Kind::Safety => format!("takt-safety-{stamp}-{unique}.db"),
        Kind::Offsite => format!("takt-backup-{stamp}-{unique}.{ARCHIVE_EXT}"),
    }
}

fn scoped_file(p: &Profile, raw: &str, kind: Kind, picked_ok: bool) -> Result<PathBuf> {
    let file = Path::new(raw);
    ensure!(
        fs::symlink_metadata(file)?.is_file(),
        "Expected a regular backup file"
    );
    let file = file.canonicalize()?;
    let parent = file.parent().context("Invalid backup path")?;
    let internal = local_dir(p)?.canonicalize()?;
    let permitted = parent == internal
        || (kind == Kind::Offsite
            && p.setting("backup.destination")?
                .is_some_and(|s| !s.is_empty() && parent == Path::new(&s)));
    ensure!(
        permitted || (picked_ok && p.picked(&file)?),
        "Choose a file using the backup picker"
    );
    if kind == Kind::Offsite {
        ensure!(
            file.extension().and_then(|e| e.to_str()) == Some(ARCHIVE_EXT),
            "Expected .untaskbackup file"
        );
    } else if !picked_ok || !p.picked(&file)? {
        ensure!(
            parent == internal && file.extension().and_then(|e| e.to_str()) == Some("db"),
            "Expected internal SQLite backup"
        );
    }
    Ok(file)
}

fn generated_name(name: &str, kind: Kind) -> bool {
    let ext = if kind == Kind::Offsite {
        ".untaskbackup"
    } else {
        ".db"
    };
    let Some(stem) = name
        .strip_prefix("takt-backup-")
        .and_then(|n| n.strip_suffix(ext))
    else {
        return false;
    };
    let Some((stamp, id)) = stem.rsplit_once('-') else {
        return false;
    };
    id.len() == 32
        && Uuid::parse_str(id).is_ok()
        && chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%dT%H-%M-%S-%3fZ").is_ok()
}

fn prune(dir: &Path, kind: Kind, keep: usize) -> Result<()> {
    let mut backups = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if generated_name(&name, kind) && entry.file_type()?.is_file() {
            backups.push((entry.metadata()?.modified()?, entry.path()));
        }
    }
    backups.sort_unstable_by(|a, b| b.cmp(a));
    for (_, file) in backups.into_iter().skip(keep) {
        match fs::remove_file(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            result => result?,
        };
    }
    Ok(())
}

// The source mutex prevents attachment writes/deletes between the DB snapshot and hard links.
fn snapshot(p: &Profile, db_path: &Path, attachments: Option<&Path>) -> Result<()> {
    let mut copy = Connection::open(db_path)?;
    {
        let db = p.connection()?;
        let backup = Backup::new(&db, &mut copy)?;
        backup.run_to_completion(256, Duration::from_millis(1), None)?;
        if let Some(dest) = attachments {
            copy_attachments(&p.dir.join("attachments"), dest)?;
        }
    }
    // Delete credentials in the copy, then compact the file to clear old pages.
    copy.execute_batch("PRAGMA journal_mode=DELETE;
        PRAGMA secure_delete=ON;
        DELETE FROM settings WHERE key GLOB 'ai_*_key' OR key GLOB 'encrypted_ai_*' OR key GLOB 'api_key*';
        VACUUM;")?;
    Ok(())
}

fn copy_attachments(source: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    let mut bytes = 0;
    let mut count = 0;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if entry.file_name() == ".trash" && entry.file_type()?.is_dir() {
            continue;
        }
        count += 1;
        ensure!(count <= MAX_FILES, "Too many attachment files");
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow!("Invalid attachment name"))?;
        ensure!(
            files::valid_name(&name) && entry.file_type()?.is_file(),
            "Invalid attachment: {name}"
        );
        let len = entry.metadata()?.len();
        bytes += len;
        ensure!(
            len <= files::MAX_BYTES && bytes <= MAX_ARCHIVE,
            "Attachments exceed archive limits"
        );
        let target = dest.join(name);
        if fs::hard_link(entry.path(), &target).is_err() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn counts(db: &Connection) -> Result<(u64, u64)> {
    let task = db.query_row(
        "SELECT count(*) FROM tasks WHERE deleted_at IS NULL",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    let note = db.query_row(
        "SELECT count(*) FROM notes WHERE deleted_at IS NULL",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    Ok((task as u64, note as u64))
}

fn create(p: &Profile, destination: &Path, kind: Kind) -> Result<Value> {
    let dir = destination.canonicalize()?;
    ensure!(
        dir.is_dir() && dir == destination,
        "Invalid or redirected backup directory"
    );
    let name = backup_name(kind);
    let path = dir.join(&name);
    let stage = TempDir::new_in(&p.root)?;
    let db_path = stage.path().join(ARCHIVE_DB);
    let attachments = stage.path().join("attachments");
    snapshot(
        p,
        &db_path,
        if kind == Kind::Offsite {
            Some(&attachments)
        } else {
            None
        },
    )?;
    let db_len = fs::metadata(&db_path)?.len();
    ensure!(db_len <= MAX_DB, "Backup database exceeds size limit");
    let created = crate::now();
    let mut output = NamedTempFile::new_in(&dir)?;
    if kind == Kind::Offsite {
        let db = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let (tasks, notes) = counts(&db)?;
        let mut zip = ZipWriter::new(output.as_file_mut());
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o600);
        zip.start_file(ARCHIVE_DB, opts)?;
        io::copy(&mut File::open(db_path)?, &mut zip)?;
        let mut files = 0;
        let mut total = db_len;
        for entry in fs::read_dir(attachments)? {
            let entry = entry?;
            total += entry.metadata()?.len();
            ensure!(total <= MAX_ARCHIVE, "Backup exceeds size limit");
            zip.start_file(
                format!("attachments/{}", entry.file_name().to_string_lossy()),
                opts,
            )?;
            io::copy(&mut File::open(entry.path())?, &mut zip)?;
            files += 1;
        }
        let manifest = Manifest {
            version: 1,
            app_version: env!("CARGO_PKG_VERSION").into(),
            created_at: created.clone(),
            task_count: tasks,
            note_count: notes,
            attachment_count: files,
            db_size_bytes: db_len,
        };
        zip.start_file(MANIFEST, opts)?;
        serde_json::to_writer(&mut zip, &manifest)?;
        zip.finish()?;
    } else {
        io::copy(&mut File::open(db_path)?, output.as_file_mut())?;
    }
    output.as_file().sync_all()?;
    let size = output.as_file().metadata()?.len();
    ensure!(size <= MAX_ARCHIVE, "Backup exceeds size limit");
    output.persist_noclobber(&path)?;
    File::open(&dir)?.sync_all()?;
    if kind == Kind::Local {
        prune(&dir, kind, MAX_LOCAL)?;
    }
    Ok(json!({"filename":name,"path":path,"createdAt":created,"sizeBytes":size}))
}

fn stream_bounded(mut reader: impl Read, mut writer: impl Write, limit: u64) -> Result<u64> {
    let count = io::copy(&mut reader.by_ref().take(limit + 1), &mut writer)?;
    ensure!(count <= limit, "Backup entry exceeds size limit");
    Ok(count)
}

fn zip_contents(path: &Path, dest: Option<&Path>) -> Result<Manifest> {
    let file = File::open(path)?;
    ensure!(
        file.metadata()?.len() <= MAX_ARCHIVE,
        "Backup exceeds size limit"
    );
    let mut zip = ZipArchive::new(file)?;
    ensure!(
        zip.len() <= MAX_FILES + 3
            && zip
                .decompressed_size()
                .is_some_and(|s| s <= MAX_ARCHIVE.into()),
        "Backup exceeds extraction limits"
    );
    ensure!(!zip.has_overlapping_files()?, "Overlapping backup entries");
    let mut manifest = None;
    let mut db_len = None;
    let mut files = 0;
    for idx in 0..zip.len() {
        let mut file = zip.by_index(idx)?;
        let name = file.name().to_owned();
        ensure!(
            !file.is_symlink() && !file.encrypted(),
            "Unsupported backup entry"
        );
        if name == "attachments/" && file.is_dir() {
            continue;
        }
        let size = file.size();
        if name == MANIFEST {
            ensure!(
                manifest.is_none() && size <= MAX_MANIFEST,
                "Invalid backup manifest"
            );
            let mut data = Vec::new();
            stream_bounded(file, &mut data, MAX_MANIFEST)?;
            let info: Manifest = serde_json::from_slice(&data)?;
            ensure!(
                info.version == 1 && DateTime::parse_from_rfc3339(&info.created_at).is_ok(),
                "Unsupported backup manifest"
            );
            manifest = Some(info);
            continue;
        }
        let limit = if name == ARCHIVE_DB {
            ensure!(db_len.replace(size).is_none(), "Duplicate database");
            MAX_DB
        } else {
            let filename = name
                .strip_prefix("attachments/")
                .context("Unknown backup entry")?;
            ensure!(files::valid_name(filename), "Invalid attachment path");
            files += 1;
            files::MAX_BYTES
        };
        ensure!(
            size <= limit && !file.is_dir(),
            "Invalid backup entry size or type"
        );
        if let Some(dir) = dest {
            let target = File::create_new(dir.join(name))?;
            let actual = stream_bounded(&mut file, &target, size)?;
            ensure!(actual == size, "Truncated backup entry");
            target.sync_all()?;
        }
    }
    let manifest = manifest.context("Backup manifest missing")?;
    ensure!(
        Some(manifest.db_size_bytes) == db_len && manifest.attachment_count == files,
        "Backup manifest does not match contents"
    );
    Ok(manifest)
}

fn unpack_database(source: &Path, dest: &Path, passphrase: Option<&str>) -> Result<()> {
    let mut input = File::open(source)?;
    let len = input.metadata()?.len();
    ensure!(len <= MAX_DB + 64, "Backup database exceeds size limit");
    let mut header = [0u8; 16];
    input.read_exact(&mut header)?;
    let mut output = File::create_new(dest)?;
    if &header == b"SQLite format 3\0" {
        output.write_all(&header)?;
        stream_bounded(input, &mut output, MAX_DB - 16)?;
    } else {
        let magic = [b"UNTASK_ENC_V1".as_slice(), b"FLUSK_ENC_V1".as_slice()]
            .into_iter()
            .find(|magic| header.starts_with(magic))
            .context("Invalid SQLite backup")?;
        let pass = passphrase
            .filter(|s| !s.is_empty())
            .context("This backup is encrypted. Please provide a passphrase.")?;
        let mut bytes = Vec::with_capacity(len as usize);
        bytes.extend_from_slice(&header[magic.len()..]);
        stream_bounded(input, &mut bytes, MAX_DB + 64 - 16)?;
        ensure!(bytes.len() >= 44, "Truncated encrypted backup");
        let (salt, rest) = bytes.split_at_mut(16);
        let (iv, rest) = rest.split_at_mut(12);
        let (tag, data) = rest.split_at_mut(16);
        let mut key = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(100_000).unwrap(),
            salt,
            pass.as_bytes(),
            &mut key,
        );
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key)
            .map_err(|_| anyhow!("Invalid encryption key"))?;
        let nonce = aead::Nonce::try_assume_unique_for_key(iv)
            .map_err(|_| anyhow!("Invalid encryption nonce"))?;
        let tag =
            aead::Tag::try_from(&tag[..]).map_err(|_| anyhow!("Invalid authentication tag"))?;
        let plaintext = aead::LessSafeKey::new(key)
            .open_in_place_separate_tag(nonce, aead::Aad::empty(), tag, data, 0..)
            .map_err(|_| anyhow!("Decryption failed. Wrong passphrase or corrupted file."))?;
        ensure!(
            plaintext.starts_with(b"SQLite format 3\0"),
            "Invalid database in encrypted file"
        );
        output.write_all(plaintext)?;
    }
    output.sync_all()?;
    Ok(())
}

fn table_columns(db: &Connection, name: &str) -> Result<Vec<String>> {
    let ty: Option<String> = db
        .query_row(
            "SELECT type FROM pragma_table_list WHERE schema='main' AND name=?",
            [name],
            |r| r.get(0),
        )
        .optional()?;
    ensure!(
        ty.as_deref() == Some("table"),
        "Missing or invalid data table: {name}"
    );
    let mut columns = db.prepare("SELECT name,hidden FROM pragma_table_xinfo(?) ORDER BY cid")?;
    let fields = columns
        .query_map([name], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(
        fields.iter().all(|(_, hidden)| *hidden == 0),
        "Unsupported generated fields in {name}"
    );
    Ok(fields.into_iter().map(|(name, _)| name).collect())
}

fn portable_setting(key: &str) -> bool {
    // These values grant access to this machine or schedule external writes.
    !key.starts_with("api_key")
        && !key.starts_with("encrypted_ai_")
        && !(key.starts_with("ai_") && key.ends_with("_key"))
        && !key.starts_with("backup.")
        && !key.starts_with("reminders.")
        && !key.starts_with("calendar.")
        && !key.starts_with("takt.reminders")
        && !matches!(
            key,
            "ai_autonomy_pending_actions"
                | "ai_ollama_base_url"
                | "ai_compatible_base_url"
                | "ai_compatible_model"
                | "app.launchAtLogin"
        )
}

// Only copy data. Use the shipped migration SQL for every table, index and trigger.
fn import_tables(source: &Path, staged: &Path, deadline: Instant) -> Result<()> {
    let src = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    src.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    let metadata = table_columns(&src, "__drizzle_migrations")?;
    ensure!(
        metadata.iter().any(|s| s == "created_at"),
        "Unrecognized backup migrations"
    );
    let stamp: i64 = src.query_row(
        "SELECT max(created_at) FROM __drizzle_migrations",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        schema::MIGRATIONS.iter().any(|m| m.0 == stamp),
        "Unsupported backup database version"
    );
    let mut dst = Connection::open(staged.join("takt.db"))?;
    dst.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA foreign_keys=OFF;")?;
    let tx = dst.transaction()?;
    tx.execute_batch("CREATE TABLE __drizzle_migrations(id INTEGER PRIMARY KEY AUTOINCREMENT,hash text NOT NULL,created_at numeric);")?;
    for &(ts, hash, sql) in schema::MIGRATIONS.iter().take_while(|m| m.0 <= stamp) {
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT INTO __drizzle_migrations(hash,created_at) VALUES (?,?)",
            params![hash, ts],
        )?;
    }
    // Restoring tasks fires scheduling triggers. Replace those generated rules with their saved generations last.
    let mut stmt = tx.prepare(
        "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*'
        AND name NOT IN ('__drizzle_migrations','reminders_mapping','calendar_links','takt_reminders_revisions','apple_task_sync_errors')
        ORDER BY CASE name WHEN 'reminder_rules' THEN 1 WHEN 'reminder_receipts' THEN 2 ELSE 0 END",
    )?;
    let tables = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for table in tables {
        // Historical migrations seed a default conversation, even in an empty schema.
        tx.execute(&format!("DELETE FROM \"{table}\""), [])?;
        let expected = table_columns(&tx, &table)?;
        let actual = table_columns(&src, &table)?;
        ensure!(
            expected.iter().all(|col| actual.contains(col)),
            "Missing fields in backup table {table}"
        );
        let cols = expected
            .iter()
            .map(|col| format!("\"{col}\""))
            .collect::<Vec<_>>()
            .join(",");
        let params = vec!["?"; expected.len()].join(",");
        let mut select = src.prepare(&format!("SELECT {cols} FROM \"{table}\" NOT INDEXED"))?;
        let mut rows = select.query([])?;
        let mut write = tx.prepare(&format!(
            "INSERT INTO \"{table}\"({cols}) VALUES ({params})"
        ))?;
        let key_col = expected.iter().position(|v| v == "key");
        let file_col = expected.iter().position(|v| v == "stored_name");
        while let Some(row) = rows.next()? {
            ensure!(Instant::now() < deadline, "Backup import timed out");
            if table == "settings"
                && !portable_setting(
                    row.get_ref(key_col.context("Settings key missing")?)?
                        .as_str()?,
                )
            {
                continue;
            }
            if table == "attachments" {
                ensure!(
                    files::valid_name(
                        row.get_ref(file_col.context("Attachment name missing")?)?
                            .as_str()?
                    ),
                    "Invalid attachment name"
                );
            }
            let values = (0..expected.len())
                .map(|i| row.get::<_, rusqlite::types::Value>(i))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            write.execute(params_from_iter(values))?;
        }
    }
    tx.commit()?;
    crate::domain::initialize(&mut dst).map_err(anyhow::Error::msg)?;
    ensure!(
        dst.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? == "ok",
        "Backup failed integrity check"
    );
    ensure!(
        !dst.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "Backup contains broken references"
    );
    ensure!(!dst.query_row("SELECT EXISTS(SELECT 1 FROM tasks t JOIN tasks p ON p.id=t.parent_id WHERE p.parent_id IS NOT NULL)",[],|r|r.get::<_,bool>(0))?,"Backup contains an invalid task hierarchy");
    dst.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    dst.close().map_err(|(_, e)| e)?;
    Ok(())
}

// Verification exercises the full import on a temporary generation before any profile selection.
fn stage_restore(
    p: &Profile,
    source: &Path,
    kind: Kind,
    passphrase: Option<&str>,
) -> Result<TempDir> {
    let deadline = Instant::now() + JOB_TIMEOUT;
    let base = p.root.join("profiles");
    let stage = TempDir::new_in(&base)?;
    let input = TempDir::new_in(&p.root)?;
    let attachments = stage.path().join("attachments");
    fs::create_dir(&attachments)?;
    let raw = input.path().join(ARCHIVE_DB);
    if kind == Kind::Offsite {
        fs::create_dir(input.path().join("attachments"))?;
        zip_contents(source, Some(input.path()))?;
        fs::rename(input.path().join("attachments"), &attachments)?;
    } else {
        unpack_database(source, &raw, passphrase)?;
        copy_attachments(&p.dir.join("attachments"), &attachments)?;
    }
    import_tables(&raw, stage.path(), deadline)?;
    Ok(stage)
}

// A restored snapshot may predate a committed write. Its old key must never recreate that write.
fn preserve_request_keys(
    p: &Profile,
    stage: &Path,
    source: &Path,
    key: Option<&str>,
) -> Result<()> {
    let mut db = Connection::open(stage.join("takt.db"))?;
    db.execute(
        "ATTACH DATABASE ? AS previous_profile",
        [p.dir
            .join("takt.db")
            .to_str()
            .context("Unsupported profile path")?],
    )?;
    let tx = db.transaction()?;
    tx.execute_batch("INSERT INTO main.cli_receipts(request_id,anchor,digest,result)
        SELECT request_id,anchor,coalesce(digest,'restored-away'),NULL FROM previous_profile.cli_receipts WHERE true
        ON CONFLICT(request_id) DO UPDATE SET result=NULL, digest=excluded.digest
        WHERE main.cli_receipts.digest IS NOT excluded.digest;")?;
    if let Some(key) = key {
        tx.execute(
            "INSERT INTO cli_receipts(request_id,anchor,digest,result) VALUES(?,?,?,?)",
            params![
                key,
                crate::now(),
                restore_digest(source),
                restore_result(source).to_string()
            ],
        )
        .context("Restore request ID already exists in selected backup")?;
    }
    tx.commit()?;
    db.execute_batch("DETACH DATABASE previous_profile; PRAGMA wal_checkpoint(TRUNCATE);")?;
    db.close().map_err(|(_, err)| err)?;
    Ok(())
}

fn restore_digest(path: &Path) -> String {
    format!("restore:{}", path.display())
}
fn restore_result(path: &Path) -> Value {
    json!({"restored":true,"path":path})
}

pub(crate) fn prior_restore(p: &Profile, req: &Value) -> Result<Option<Value>> {
    let Some(key) = req["requestId"].as_str() else {
        return Ok(None);
    };
    ensure!(
        !key.trim().is_empty() && key.len() <= 256,
        "Invalid request ID"
    );
    let source = Path::new(field(req, "source")?);
    let prior: Option<(Option<String>, Option<String>)> = p
        .connection()?
        .query_row(
            "SELECT digest,result FROM cli_receipts WHERE request_id=?",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((digest, result)) = prior else {
        return Ok(None);
    };
    ensure!(
        digest.as_deref() == Some(&restore_digest(source)),
        "Request ID already used for a different operation"
    );
    Ok(Some(serde_json::from_str(&result.context(
        "This operation was discarded by a later restore",
    )?)?))
}

fn restore(
    p: &Profile,
    source: &Path,
    kind: Kind,
    passphrase: Option<&str>,
    key: Option<&str>,
) -> Result<()> {
    let stage = stage_restore(p, source, kind, passphrase)?;
    preserve_request_keys(p, stage.path(), source, key)?;
    let base = p.root.join("profiles");
    let attachments = stage.path().join("attachments");
    // The old generation remains intact, including its original attachment files.
    create(p, &local_dir(p)?, Kind::Safety)?;
    File::open(stage.path().join("takt.db"))?.sync_all()?;
    File::open(&attachments)?.sync_all()?;
    File::open(stage.path())?.sync_all()?;
    let new_id = Uuid::new_v4();
    fs::rename(stage.path(), base.join(new_id.to_string()))?;
    File::open(&base)?.sync_all()?;
    profile::select(&p.root, new_id)
}

fn list(p: &Profile) -> Result<Value> {
    let s = read_settings(p)?;
    let dir = if s.destination.is_empty() {
        local_dir(p)?
    } else {
        PathBuf::from(s.destination)
    };
    let mut entries = Vec::new();
    if let Ok(files) = fs::read_dir(dir) {
        for entry in files {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file()
                || path.extension().and_then(|s| s.to_str()) != Some(ARCHIVE_EXT)
            {
                continue;
            }
            if let Ok(manifest) = zip_contents(&path, None) {
                entries.push(json!({"path":path,"filename":entry.file_name().to_string_lossy(),"createdAt":manifest.created_at,
                    "sizeBytes":entry.metadata()?.len(),"taskCount":manifest.task_count,"noteCount":manifest.note_count,"attachmentCount":manifest.attachment_count}));
            }
        }
    }
    entries.sort_by(|a, b| b["createdAt"].as_str().cmp(&a["createdAt"].as_str()));
    Ok(json!({"backups":entries}))
}

fn execute(p: &Profile, channel: &str, req: &Value) -> Result<Value> {
    match channel {
        "backup:cli-list" => {
            let mut result = list(p)?;
            let entries = result["backups"]
                .as_array_mut()
                .context("Expected backups")?;
            for entry in fs::read_dir(local_dir(p)?)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if entry.file_type()?.is_file()
                    && (generated_name(&name, Kind::Local)
                        || generated_name(
                            &name.replacen("takt-safety-", "takt-backup-", 1),
                            Kind::Safety,
                        ))
                {
                    let metadata = entry.metadata()?;
                    entries.push(json!({"path":entry.path(),"filename":name,"sizeBytes":metadata.len(),"createdAt":chrono::DateTime::<Utc>::from(metadata.modified()?).to_rfc3339()}));
                }
            }
            entries.sort_by(|a, b| b["createdAt"].as_str().cmp(&a["createdAt"].as_str()));
            Ok(result)
        }
        "backup:cli-verify" | "backup:cli-restore" => {
            let source = Path::new(field(req, "source")?);
            ensure!(
                source.is_absolute() && fs::symlink_metadata(source)?.is_file(),
                "Expected a regular backup file"
            );
            let kind = if source.extension().and_then(|v| v.to_str()) == Some(ARCHIVE_EXT) {
                Kind::Offsite
            } else {
                Kind::Local
            };
            if channel.ends_with("verify") {
                stage_restore(p, source, kind, None)?;
                Ok(json!({"verified":true,"path":source}))
            } else {
                restore(p, source, kind, None, req["requestId"].as_str())?;
                Ok(restore_result(source))
            }
        }
        "backup:create" => create(p, &local_dir(p)?, Kind::Local),
        "backup:offsite-create" => {
            let s = read_settings(p)?;
            ensure!(
                !s.destination.is_empty(),
                "Set backup destination before running offsite backup"
            );
            let dest = Path::new(&s.destination);
            let result = create(p, dest, Kind::Offsite)?;
            prune(dest, Kind::Offsite, s.retention)?;
            Ok(result)
        }
        "backup:import" | "backup:offsite-restore" => {
            let kind = if channel == "backup:import" {
                Kind::Local
            } else {
                Kind::Offsite
            };
            let path = scoped_file(p, field(req, "source")?, kind, true)?;
            restore(p, &path, kind, req["passphrase"].as_str(), None)?;
            Ok(Value::Null)
        }
        "backup:offsite-read-manifest" => {
            let path = scoped_file(p, field(req, "source")?, Kind::Offsite, true)?;
            Ok(json!(zip_contents(&path, None)?))
        }
        "backup:get-settings" => Ok(json!(read_settings(p)?)),
        "backup:set-settings" => set_settings(p, req),
        "backup:list-with-manifests" => list(p),
        "backup:delete" | "backup:reveal" => {
            let path = scoped_file(p, field(req, "path")?, Kind::Offsite, false)?;
            if channel == "backup:delete" {
                fs::remove_file(path)?;
            } else {
                crate::desktop::open_file(&path, true)?;
            }
            Ok(Value::Null)
        }
        _ => bail!("Unknown backup command: {channel}"),
    }
}

pub(crate) async fn dispatch(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value> {
    if matches!(
        channel,
        "backup:pick-destination-folder" | "backup:pick-offsite-file"
    ) {
        let folder = channel.ends_with("-folder");
        let dialog = rfd::AsyncFileDialog::new();
        let selection = if folder {
            dialog
                .set_title("Choose backup destination folder")
                .pick_folder()
                .await
        } else {
            dialog
                .set_title("Select Takt backup")
                .add_filter(
                    "Takt and Untask backups",
                    &[ARCHIVE_EXT, "db", "sqlite", "enc"],
                )
                .pick_file()
                .await
        };
        let Some(selected) = selection else {
            return Ok(json!({"canceled":true}));
        };
        let path = selected.path().canonicalize()?;
        app.state::<Profile>().remember_path(&path)?;
        if folder {
            return Ok(json!({"canceled":false,"destination":path}));
        }
        let mut header = [0u8; 16];
        File::open(&path)?.read_exact(&mut header)?;
        let format = if header.starts_with(b"PK") {
            "archive"
        } else if header == *b"SQLite format 3\0" {
            "database"
        } else if header.starts_with(b"UNTASK_ENC_V1") || header.starts_with(b"FLUSK_ENC_V1") {
            "encrypted"
        } else {
            bail!("Unrecognized backup format");
        };
        return Ok(json!({"canceled":false,"source":path,"format":format}));
    }
    let app = app.clone();
    let channel = channel.to_owned();
    let arg = args.first().cloned().unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || execute(&app.state::<Profile>(), &channel, &arg))
        .await?
}

fn interval(s: &Settings) -> Duration {
    Duration::from_secs(match s.frequency.as_str() {
        "hourly" => 3600,
        "weekly" => 7 * 86400,
        _ => 86400,
    })
}

pub(crate) fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let p = app.state::<Profile>();
        let mut failed = None;
        loop {
            let s = match read_settings(&p) {
                Ok(s) => s,
                Err(_) => return,
            };
            let base = failed.or_else(|| {
                s.last_run_at
                    .as_deref()
                    .and_then(|d| DateTime::parse_from_rfc3339(d).ok())
                    .map(|d| d.with_timezone(&Utc))
            });
            let elapsed = base.map(|t| (Utc::now() - t).to_std().unwrap_or_default());
            let delay = elapsed.map_or(Duration::ZERO, |elapsed| {
                interval(&s).saturating_sub(elapsed)
            });
            tokio::select! {
                _=p.backup_changed.notified()=>{failed=None;continue;}
                _=tokio::time::sleep(delay)=>{}
            }
            let _guard = p.operations.read().await;
            if p.restoring.load(Ordering::Acquire) {
                return;
            }
            let handle = app.clone();
            let result = tauri::async_runtime::spawn_blocking(move || -> Result<()> {
                let p = handle.state::<Profile>();
                create(&p, &local_dir(&p)?, Kind::Local)?;
                if !read_settings(&p)?.destination.is_empty() {
                    execute(&p, "backup:offsite-create", &Value::Null)?;
                }
                p.set(LAST_RUN, &crate::now())
            })
            .await;
            failed = if matches!(result, Ok(Ok(()))) {
                None
            } else {
                Some(Utc::now())
            };
        }
    });
}
