use super::*;
use std::io::Cursor;

fn profile() -> (TempDir, Profile) {
    let dir = tempfile::tempdir().unwrap();
    let p = Profile::open(dir.path().canonicalize().unwrap().join("app")).unwrap();
    (dir, p)
}

fn current(p: &Profile) -> PathBuf {
    let id = fs::read_to_string(p.root.join("current")).unwrap();
    p.root.join("profiles").join(id.trim())
}

fn add_task(p: &Profile, title: &str) -> String {
    crate::domain::dispatch(
        &mut p.connection().unwrap(),
        "task:create",
        &[json!({"title":title})],
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn restores_data_and_attachments_in_new_generation() {
    let (temp, p) = profile();
    let dest = temp.path().canonicalize().unwrap().join("external");
    fs::create_dir(&dest).unwrap();
    p.remember_path(&dest).unwrap();
    let cfg = json!({"destination":dest,"frequency":"weekly","retention":2});
    execute(&p, "backup:set-settings", &cfg).unwrap();
    let task = add_task(&p, "Packed task");
    crate::domain::dispatch(
        &mut p.connection().unwrap(),
        "task:update",
        &[json!({"id":task,"reminderIntervalMinutes":120})],
    )
    .unwrap();
    // The restored rule keeps its outstanding snooze and original phase.
    p.connection()
        .unwrap()
        .execute(
            "INSERT INTO reminder_receipts(rule_id,at,action,snooze_until)
        SELECT id,started+7200,'30m',started+9000 FROM reminder_rules WHERE task_id=?",
            [&task],
        )
        .unwrap();
    let file = format!("{}.pdf", Uuid::new_v4());
    fs::write(p.dir.join("attachments").join(&file), b"attachment content").unwrap();
    p.connection().unwrap().execute("INSERT INTO attachments(id,task_id,stored_name,original_name,size) VALUES('a',?1,?2,'doc.pdf',18)",params![task,file]).unwrap();
    p.connection().unwrap().execute_batch("INSERT INTO conversations(id,title) VALUES ('thread','Imported thread');
        INSERT INTO chat_messages(id,conversation_id,role,content,tool_calls,chips,created_at)
        VALUES ('message','thread','assistant','Imported message','[]','[]',strftime('%Y-%m-%dT%H:%M:%fZ','now'));").unwrap();
    // Pending tool actions must not execute when a restored profile starts.
    p.set("ai_inception_key", "secret credential").unwrap();
    p.set("ai_ollama_base_url", "example").unwrap();
    // An imported profile must ask for the destination again before sending AI requests.
    p.set("ai_provider", "compatible").unwrap();
    p.set("ai_compatible_base_url", "https://models.example/v1")
        .unwrap();
    p.set("ai_compatible_model", "org/model").unwrap();
    p.set("reminders.sync_enabled", "true").unwrap();
    p.set("calendar.sync_enabled", "true").unwrap();
    p.set("calendar.sync_id", "external-account").unwrap();
    p.connection().unwrap().execute(
        "INSERT INTO calendar_links(task_id,baseline,event_id) VALUES (?,'{}','device-specific')",
        [&task]).unwrap();
    p.set("ai_autonomy_pending_actions", r#"[{"actionId":"old"}]"#)
        .unwrap();
    p.set("user.name", "Alex").unwrap();
    let archive = execute(&p, "backup:offsite-create", &Value::Null).unwrap();
    let source = Path::new(archive["path"].as_str().unwrap());
    assert_eq!(zip_contents(source, None).unwrap().task_count, 1);
    let list = execute(&p, "backup:list-with-manifests", &Value::Null).unwrap();
    assert_eq!(list["backups"][0]["attachmentCount"], 1);
    add_task(&p, "Only before restore");
    let before = current(&p);
    execute(&p, "backup:offsite-restore", &json!({"source":source})).unwrap();
    let restored = current(&p);
    assert_ne!(before, restored);
    assert!(before.join("takt.db").is_file());
    assert_eq!(
        fs::read(restored.join("attachments").join(&file)).unwrap(),
        b"attachment content"
    );
    let db = Connection::open(restored.join("takt.db")).unwrap();
    let snooze: (i64, i64) = db
        .query_row(
            "SELECT minutes,snooze_until-started FROM reminder_rules r
        JOIN reminder_receipts s ON r.id=s.rule_id WHERE task_id=?",
            [&task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(snooze, (120, 9000));
    assert_eq!(
        db.query_row("SELECT title FROM tasks", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "Packed task"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT value FROM settings WHERE key='user.name'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "Alex"
    );
    assert_eq!(db.query_row("SELECT c.title,m.content,m.tool_calls,m.chips FROM conversations c JOIN chat_messages m ON m.conversation_id=c.id WHERE m.id='message'",[],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))).unwrap(),
        ("Imported thread".to_owned(),"Imported message".to_owned(),"[]".to_owned(),"[]".to_owned()));
    assert_eq!(
        db.query_row("SELECT count(*) FROM calendar_links", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(db.query_row("SELECT count(*) FROM settings WHERE key IN ('ai_inception_key','ai_ollama_base_url','ai_compatible_base_url','ai_compatible_model','reminders.sync_enabled','calendar.sync_enabled','calendar.sync_id','backup.destination','ai_autonomy_pending_actions')",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert!(fs::read_dir(local_dir(&p).unwrap()).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with("takt-safety-")));
}

#[test]
fn broken_backup_does_not_change_selector() {
    let (temp, p) = profile();
    let before = current(&p);
    let path = temp.path().join("broken.untaskbackup");
    fs::write(&path, b"invalid archive").unwrap();
    p.remember_path(&path).unwrap();
    assert!(execute(&p, "backup:offsite-restore", &json!({"source":path})).is_err());
    assert_eq!(current(&p), before);
    assert!(p
        .connection()
        .unwrap()
        .query_row("SELECT 1", [], |r| r.get::<_, i64>(0))
        .is_ok());
}

#[test]
fn restored_data_requires_ordinary_tables_and_only_copies_known_fields() {
    let (temp, p) = profile();
    let archive = execute(&p, "backup:create", &Value::Null).unwrap();
    let path = Path::new(archive["path"].as_str().unwrap());
    {
        let db = Connection::open(path).unwrap();
        db.execute_batch(
            "ALTER TABLE memory_events RENAME TO displaced;
            CREATE VIEW memory_events AS SELECT * FROM displaced;",
        )
        .unwrap();
    }
    let before = current(&p);
    assert!(execute(&p, "backup:import", &json!({"source":path})).is_err());
    assert_eq!(current(&p), before);
    let outside = temp.path().join("file.db");
    fs::copy(path, &outside).unwrap();
    assert!(scoped_file(&p, outside.to_str().unwrap(), Kind::Local, true).is_err());
    assert!(execute(&p, "backup:delete", &json!({"path":outside})).is_err());
}

#[test]
fn verifies_legacy_encrypted_header_and_authentication() {
    let (temp, p) = profile();
    add_task(&p, "Legacy encrypted");
    let backup = execute(&p, "backup:create", &Value::Null).unwrap();
    let bytes = fs::read(backup["path"].as_str().unwrap()).unwrap();
    let salt = [1; 16];
    let iv = [2; 12];
    let mut key = [0; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(100_000).unwrap(),
        &salt,
        b"secret",
        &mut key,
    );
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key).unwrap());
    let mut data = bytes;
    let tag = key
        .seal_in_place_separate_tag(
            aead::Nonce::assume_unique_for_key(iv),
            aead::Aad::empty(),
            &mut data,
        )
        .unwrap();
    let input = temp.path().join("encrypted.db");
    let joined = [b"FLUSK_ENC_V1".as_slice(), &salt, &iv, tag.as_ref(), &data].concat();
    fs::write(&input, joined).unwrap();
    p.remember_path(&input).unwrap();
    let attachment = format!("{}.txt", Uuid::new_v4());
    fs::write(p.dir.join("attachments").join(&attachment), b"keep").unwrap();
    let before = current(&p);
    assert!(execute(
        &p,
        "backup:import",
        &json!({"source":input,"passphrase":"wrong"})
    )
    .is_err());
    assert_eq!(current(&p), before);
    execute(
        &p,
        "backup:import",
        &json!({"source":input,"passphrase":"secret"}),
    )
    .unwrap();
    assert_eq!(
        fs::read(current(&p).join("attachments").join(attachment)).unwrap(),
        b"keep"
    );
}

#[test]
fn rejects_unexpected_archive_entries_and_bounds_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.untaskbackup");
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    zip.start_file("unexpected.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"unexpected").unwrap();
    zip.finish().unwrap();
    assert!(zip_contents(&path, Some(dir.path())).is_err());
    assert!(!dir.path().join("unexpected.txt").exists());
    assert!(stream_bounded(Cursor::new(b"12345"), Vec::new(), 3).is_err());
}

#[test]
fn retention_only_removes_generated_backups() {
    let temp = tempfile::tempdir().unwrap();
    for _ in 0..4 {
        fs::write(temp.path().join(backup_name(Kind::Offsite)), b"file").unwrap();
    }
    let manual = temp
        .path()
        .join("backup-2026-03-01T04-05-00-000Z.untaskbackup");
    fs::write(&manual, b"keep").unwrap();
    prune(temp.path(), Kind::Offsite, 2).unwrap();
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 3);
    assert!(manual.exists());
}

#[test]
fn restores_early_untask_schema_and_migrates_payload() {
    let (temp, p) = profile();
    let source = temp.path().join("old.db");
    let db = Connection::open(&source).unwrap();
    let (stamp, hash, sql) = schema::MIGRATIONS[0];
    db.execute_batch(sql).unwrap();
    db.execute_batch("CREATE TABLE __drizzle_migrations(id serial primary key,hash text not null,created_at numeric);
        INSERT INTO tasks(id,title,client) VALUES ('t','Legacy task','Work');
        INSERT INTO scratchpad(id,content) VALUES ('n','Legacy note');").unwrap();
    db.execute(
        "INSERT INTO __drizzle_migrations(hash,created_at) VALUES (?,?)",
        params![hash, stamp],
    )
    .unwrap();
    drop(db);
    p.remember_path(&source).unwrap();
    execute(&p, "backup:import", &json!({"source":source})).unwrap();
    let db = Connection::open(current(&p).join("takt.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT tags FROM tasks WHERE id='t'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        r#"["work"]"#
    );
    assert_eq!(
        db.query_row("SELECT content FROM notes WHERE id='n'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "# Migrated notes\n\nLegacy note"
    );
}

#[test]
fn cli_verifies_without_switching_profiles() {
    let (temp, p) = profile();
    add_task(&p, "old");
    let snapshot = execute(&p, "backup:create", &Value::Null).unwrap();
    let before = current(&p);
    let list = execute(&p, "backup:cli-list", &Value::Null).unwrap();
    assert!(list["backups"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["path"] == snapshot["path"]));
    // A user-selected path outside the configured backup folder stays CLI-only.
    let external = temp.path().join("chosen.db");
    fs::copy(snapshot["path"].as_str().unwrap(), &external).unwrap();
    let request = json!({"source":external});
    assert_eq!(
        execute(&p, "backup:cli-verify", &request).unwrap()["verified"],
        true
    );
    assert_eq!(current(&p), before);
    add_task(&p, "new");
    assert_eq!(
        execute(&p, "backup:cli-restore", &request).unwrap()["restored"],
        true
    );
    assert_ne!(current(&p), before);
    let restored = Connection::open(current(&p).join("takt.db")).unwrap();
    assert_eq!(counts(&restored).unwrap().0, 1);
}

#[test]
fn restore_retries_preserve_abandoned_write_keys() {
    let (_temp, old) = profile();
    let do_write = |p: &Profile, title: &str, key: &str| {
        crate::domain::dispatch_cli(
            &mut p.connection().unwrap(),
            &p.dir,
            "task:create",
            &[json!({"title":title})],
            Some(key),
        )
    };
    let before = do_write(&old, "before", "kept").unwrap();
    let snapshot = execute(&old, "backup:create", &Value::Null).unwrap();
    let abandoned = do_write(&old, "superseded", "discarded").unwrap();
    let arg = json!({"source":snapshot["path"],"requestId":"restore-1"});
    assert!(prior_restore(&old, &arg).unwrap().is_none());
    let result = execute(&old, "backup:cli-restore", &arg).unwrap();
    let root = old.root.clone();
    drop(old);
    let restored = Profile::open(root).unwrap();
    assert_eq!(prior_restore(&restored, &arg).unwrap().unwrap(), result);
    assert!(prior_restore(
        &restored,
        &json!({"source":"another.db","requestId":"restore-1"})
    )
    .is_err());
    assert_eq!(do_write(&restored, "before", "kept").unwrap(), before);
    assert!(do_write(&restored, "superseded", "discarded")
        .unwrap_err()
        .to_string()
        .contains("profile restore"));
    assert!(crate::domain::dispatch(
        &mut restored.connection().unwrap(),
        "task:get",
        &[abandoned["id"].clone()]
    )
    .is_err());
}

#[test]
fn trashed_task_from_backup_keeps_its_attachment() {
    let (temp, p) = profile();
    let dest = temp.path().canonicalize().unwrap().join("archive");
    fs::create_dir(&dest).unwrap();
    p.remember_path(&dest).unwrap();
    execute(
        &p,
        "backup:set-settings",
        &json!({"destination":dest,"frequency":"weekly","retention":2}),
    )
    .unwrap();
    let task = add_task(&p, "Recover after restore");
    let file = format!("{}.txt", Uuid::new_v4());
    fs::write(p.dir.join("attachments").join(&file), b"keep").unwrap();
    p.connection().unwrap().execute("INSERT INTO attachments(id,task_id,stored_name,original_name,size) VALUES('keep',?1,?2,'source.txt',4)",params![task,file]).unwrap();
    crate::domain::dispatch(&mut p.connection().unwrap(), "task:delete", &[json!(task)]).unwrap();
    let backup = execute(&p, "backup:offsite-create", &Value::Null).unwrap();
    execute(
        &p,
        "backup:offsite-restore",
        &json!({"source":backup["path"]}),
    )
    .unwrap();
    let restored = current(&p);
    let mut db = Connection::open(restored.join("takt.db")).unwrap();
    assert_eq!(
        crate::domain::dispatch(&mut db, "task:trash", &[]).unwrap()[0]["id"],
        task
    );
    crate::domain::dispatch(&mut db, "task:restore", &[json!({"ids":[task]})]).unwrap();
    assert_eq!(
        fs::read(restored.join("attachments").join(file)).unwrap(),
        b"keep"
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM attachments WHERE task_id=?",
            [task],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
