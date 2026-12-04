use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

const LIST: &str = "takt-list";

// The fake implements the same list-scoped JSON contract. Tests never instantiate EventKit or request access.
#[derive(Default)]
struct FakeStore {
    rows: RefCell<BTreeMap<String, Value>>,
    fail: Cell<Option<&'static str>>,
    count: Cell<u32>,
}

impl FakeStore {
    fn insert(&self, id: &str, title: &str) {
        self.rows.borrow_mut().insert(
            id.into(),
            json!({"reminderId":id,"externalId":format!("cloud-{id}"),
            "title":title,"isCompleted":false,"priority":0}),
        );
    }

    fn call(&self, op: &str, input: Value) -> Result<Value> {
        if self.fail.get() == Some(op) {
            bail!("injected {op} failure");
        }
        if op == "ensure" {
            return Ok(json!({"listId": LIST,"sourceId":"cloud","sourceTitle":"iCloud"}));
        }
        ensure!(input["listId"] == LIST, "Write outside Takt");
        let mut rows = self.rows.borrow_mut();
        match op {
            "fetch" => Ok(json!(rows.values().collect::<Vec<_>>())),
            "create" => {
                let seq = self.count.get() + 1;
                self.count.set(seq);
                let id = format!("device-{seq}");
                let mut row = input;
                if let Some(at) = row["signalAt"].as_i64() {
                    row["dueDate"] = json!(chrono::DateTime::from_timestamp(at, 0)
                        .unwrap()
                        .to_rfc3339());
                }
                row["reminderId"] = json!(id);
                row["externalId"] = json!(format!("cloud-{seq}"));
                row["isCompleted"] = json!(false);
                rows.insert(id, row.clone());
                Ok(row)
            }
            "update" | "delete" | "complete" | "rename-signal" => {
                let id = input["reminderId"].as_str().unwrap();
                let row = rows.get_mut(id).context("Unknown reminder")?;
                if op == "rename-signal" {
                    row["title"] = input["title"].clone();
                } else if op == "update" {
                    if let Some(alarms) = input.get("alarms") {
                        row["alarms"] = alarms.clone();
                    }
                    if input["alarmOnly"] != true {
                        for key in ["title", "dueDate", "notes", "priority"] {
                            row[key] = input[key].clone();
                        }
                    }
                } else if op == "complete" {
                    row["isCompleted"] = json!(true);
                } else {
                    rows.remove(id);
                }
                Ok(Value::Null)
            }
            _ => bail!("Unexpected operation"),
        }
    }
}

struct Fixture {
    db: Mutex<Connection>,
    store: FakeStore,
}

impl Fixture {
    fn new() -> Self {
        let mut db = Connection::open_in_memory().unwrap();
        crate::domain::initialize(&mut db).unwrap();
        write_setting(&db, sync::ENABLED, "true").unwrap();
        Self {
            db: Mutex::new(db),
            store: FakeStore::default(),
        }
    }

    fn set(&self, key: &str, value: &str) {
        write_setting(&lock_db(&self.db).unwrap(), key, value).unwrap();
    }
    fn edit(&self, op: &str, arg: Value) -> Value {
        crate::domain::dispatch(&mut lock_db(&self.db).unwrap(), op, &[arg]).unwrap()
    }
    fn tasks(&self) -> Vec<Value> {
        self.edit("task:list", Value::Null)
            .as_array()
            .unwrap()
            .clone()
    }
    fn run(&self, mode: sync::Mode) -> Result<bool> {
        let mut changed = false;
        sync::reconcile(
            &self.db,
            LIST,
            mode,
            &|op, input| self.store.call(op, input),
            &mut changed,
            &|| false,
        )?;
        Ok(changed)
    }
    fn sync(&self) -> bool {
        self.run(sync::Mode::Sync).unwrap()
    }
    fn link_count(&self) -> i64 {
        lock_db(&self.db)
            .unwrap()
            .query_row("SELECT count(*) FROM reminders_mapping", [], |r| r.get(0))
            .unwrap()
    }
}

#[test]
fn filter_export_and_local_lifecycle() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Due","dueDate":"2040-01-03","priority":"high","body":
        r#"[{"type":"heading","content":[{"type":"text","text":"Notes"}],"props":{"level":2}}]"#}),
    );
    let later = f.edit("task:create", json!({"title":"Today","today":true}));
    f.edit("task:create", json!({"title":"Someday"}));
    assert!(!f.sync());
    assert_eq!(f.link_count(), 1);
    let initial = f.store.rows.borrow()["device-1"].clone();
    assert_eq!(initial["priority"], 1);
    assert_eq!(initial["dueDate"], "2040-01-03T09:00");
    assert_eq!(initial["notes"], "## Notes");

    f.set(sync::FILTER, "today");
    f.run(sync::Mode::Filter).unwrap();
    assert_eq!(f.link_count(), 2);
    f.set(sync::FILTER, "all");
    f.run(sync::Mode::Filter).unwrap();
    assert_eq!(f.link_count(), 3);
    f.set(sync::FILTER, "today");
    f.run(sync::Mode::Filter).unwrap();
    assert_eq!(f.link_count(), 2);

    f.edit(
        "task:update",
        json!({"id":task["id"],"title":"Revised","priority":"low","body":null}),
    );
    f.sync();
    assert_eq!(f.store.rows.borrow()["device-1"]["title"], "Revised");
    assert!(f.store.rows.borrow()["device-1"]["notes"].is_null());
    f.edit("task:complete", task["id"].clone());
    f.edit("task:delete", later["id"].clone());
    f.sync();
    assert_eq!(f.link_count(), 0);
    assert_eq!(f.store.rows.borrow().len(), 1);
    assert_eq!(f.store.rows.borrow()["device-1"]["isCompleted"], true);

    f.edit("task:reopen", task["id"].clone());
    f.sync();
    assert_eq!(f.link_count(), 1);
    assert_eq!(f.store.rows.borrow().len(), 2);
}

#[test]
fn remote_import_conflict_rekey_and_completion() {
    let f = Fixture::new();
    f.store.insert("phone", "Remote");
    {
        let mut rows = f.store.rows.borrow_mut();
        let r = rows.get_mut("phone").unwrap();
        r["notes"] = json!("Imported notes");
        r["recurrence"] = json!("weekly");
        r["dueDate"] = json!("2040-05-01T10:30");
        r["priority"] = json!(4);
    }
    f.set(sync::IMPORT, "false");
    assert!(!f.sync());
    assert!(f.tasks().is_empty());
    f.set(sync::IMPORT, "true");
    assert!(f.sync());
    let task = f.tasks().remove(0);
    assert_eq!(task["status"], "inbox");
    assert_eq!(task["recurrence"], "weekly");
    assert_eq!(task["body"], "Imported notes");
    assert_eq!(task["priority"], "high");
    {
        let mut rows = f.store.rows.borrow_mut();
        let mut r = rows.remove("phone").unwrap();
        r["reminderId"] = json!("rekey");
        r["notes"] = json!("Phone notes");
        r["title"] = json!("Renamed");
        r["priority"] = json!(9);
        rows.insert("rekey".into(), r);
    }
    assert!(f.sync());
    let tasks = f.tasks();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["body"], "Imported notes");
    assert_eq!(tasks[0]["title"], "Renamed");
    assert_eq!(tasks[0]["priority"], "low");
    assert_eq!(f.link_count(), 1);

    // Independent edits inside the same clock tick are distinguished by domain event UUID.
    f.edit(
        "task:update",
        json!({"id":task["id"],"title":"Laptop edit"}),
    );
    f.store.rows.borrow_mut().get_mut("rekey").unwrap()["title"] = json!("Phone edit");
    assert!(!f.sync());
    assert_eq!(f.store.rows.borrow()["rekey"]["title"], "Laptop edit");
    f.edit(
        "task:update",
        json!({"id":task["id"],"title":"Local again"}),
    );
    f.store.rows.borrow_mut().get_mut("rekey").unwrap()["title"] = json!("Phone wins pull-only");
    assert!(f.run(sync::Mode::Pull).unwrap());
    assert_eq!(f.tasks()[0]["title"], "Phone wins pull-only");
    f.store.rows.borrow_mut().get_mut("rekey").unwrap()["isCompleted"] = json!(true);
    assert!(f.sync());
    assert!(f
        .tasks()
        .iter()
        .any(|t| t["id"] == task["id"] && t["status"] == "done"));
    assert_eq!(f.link_count(), 0);
}

#[test]
fn missing_calendar_mirror_preserves_task_on_other_mac() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Mirrored","dueDate":"2042-06-01"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    f.sync();
    f.db.lock()
        .unwrap()
        .execute(
            "INSERT INTO calendar_links(task_id,event_id,baseline) VALUES (?,'mirror','{}')",
            [&task],
        )
        .unwrap();
    // Reminders delivers its deletion first. Keep the local task until Calendar delivers its own change.
    f.store.rows.borrow_mut().clear();
    assert!(!f.sync());
    assert_eq!(f.tasks()[0]["status"], "inbox");
    assert_eq!(f.link_count(), 1);
    f.edit("task:update", json!({"id":task,"dueDate":null}));
    f.db.lock()
        .unwrap()
        .execute("DELETE FROM calendar_links WHERE task_id=?", [&task])
        .unwrap();
    assert!(!f.sync());
    assert_eq!(f.link_count(), 0);
    assert_eq!(f.tasks()[0]["status"], "inbox");
    assert!(f.tasks()[0]["dueDate"].is_null());
}

#[test]
fn failed_fetch_never_implies_deletion() {
    for cancel in [false, true] {
        let f = Fixture::new();
        if cancel {
            f.set("task_statuses", r#"{"enabled":["inbox","active","cancelled","done"],"order":["active","cancelled","done"]}"#);
        }
        f.store.insert("phone", "Only");
        f.sync();
        f.store.fail.set(Some("fetch"));
        assert!(f.run(sync::Mode::Sync).is_err());
        assert_eq!(f.link_count(), 1);
        assert_eq!(f.tasks()[0]["status"], "inbox");
        f.store.fail.set(None);
        f.store.rows.borrow_mut().clear();
        f.sync();
        assert_eq!(
            f.tasks()[0]["status"],
            if cancel { "cancelled" } else { "done" }
        );
        assert_eq!(f.link_count(), 0);
    }
}

#[test]
fn retry_recovers_create_and_failed_delete() {
    let f = Fixture::new();
    f.set(sync::FILTER, "all");
    let task = f.edit("task:create", json!({"title":"Retry"}));
    f.sync();
    // Simulate process loss after saving EventKit and before persisting its mapping.
    lock_db(&f.db)
        .unwrap()
        .execute("DELETE FROM reminders_mapping", [])
        .unwrap();
    f.sync();
    assert_eq!(f.store.rows.borrow().len(), 1);
    assert_eq!(f.tasks().len(), 1);
    assert_eq!(f.link_count(), 1);
    f.edit("task:delete", task["id"].clone());
    f.store.fail.set(Some("delete"));
    assert!(f.run(sync::Mode::Sync).is_err());
    let id = task["id"].as_str().unwrap();
    let snapshot = task_sync_status(&lock_db(&f.db).unwrap(), "reminders", id).unwrap();
    assert!(snapshot["lastError"].as_str().unwrap().contains("delete"));
    assert!(snapshot["remoteId"].is_string());
    assert_eq!(snapshot["eligible"], false);
    f.store.fail.set(None);
    f.sync();
    let snapshot = task_sync_status(&lock_db(&f.db).unwrap(), "reminders", id).unwrap();
    assert!(snapshot["lastError"].is_null());
    assert!(snapshot["remoteId"].is_null());
    assert_eq!(f.link_count(), 0);
    assert!(f.store.rows.borrow().is_empty());
}

#[test]
fn switch_list_and_disable_preserve_data() {
    let f = Fixture::new();
    f.store.insert("phone", "Read me");
    f.sync();
    f.set(sync::LIST_ID, "list-on-old-Mac");
    let list = sync::select_list(
        &f.db,
        sync::ListAction::Connect(Some("cloud")),
        &|op, input| f.store.call(op, input),
    )
    .unwrap();
    assert_eq!(list, LIST);
    assert_eq!(f.link_count(), 0);
    assert_eq!(f.tasks()[0]["status"], "inbox");
    assert_eq!(f.store.rows.borrow().len(), 1);
    f.set(sync::ENABLED, "false");
    assert!(f.run(sync::Mode::Sync).is_err());
    assert_eq!(f.tasks().len(), 1);
}

#[test]
fn legacy_reminder_account_is_backfilled_without_relinking() {
    let f = Fixture::new();
    f.store.insert("existing", "Phone");
    f.sync();
    f.set(sync::LIST_ID, LIST);
    let list = sync::select_list(&f.db, sync::ListAction::Resume, &|op, input| {
        assert_eq!(input["listId"], LIST);
        assert!(input["sourceId"].is_null());
        assert_eq!(input["attach"], false);
        f.store.call(op, input)
    })
    .unwrap();
    assert_eq!(list, LIST);
    assert_eq!(f.link_count(), 1);
    let wrong = sync::select_list(
        &f.db,
        sync::ListAction::Connect(Some("exchange")),
        &|op, input| f.store.call(op, input),
    );
    assert!(wrong.is_err());
    let db = lock_db(&f.db).unwrap();
    assert_eq!(setting(&db, sync::SOURCE_ID, "").unwrap(), "cloud");
    assert_eq!(setting(&db, sync::SOURCE_TITLE, "").unwrap(), "iCloud");
}

#[test]
fn plans_due_offsets_cancellation_and_sound() {
    let f = Fixture::new();
    let day = "2040-06-05";
    let at = dates::due(day).unwrap();
    assert_eq!(at.format("%H:%M").to_string(), "09:00");
    assert!(dates::due("2040-02-31").is_none());
    assert_eq!(
        dates::due("2040-06-05T05:30:00Z").unwrap().timestamp(),
        dates::due("2040-06-05T08:30:00+03:00").unwrap().timestamp()
    );
    for (offset, secs) in [
        ("at_due", 0),
        ("15m", 900),
        ("1h", 3600),
        ("1d", 86400),
        ("bad", 0),
    ] {
        assert_eq!(dates::offset(offset).0, secs);
    }
    let task = f.edit(
        "task:create",
        json!({"title":"Meeting","dueDate":"2040-06-05T09:00","reminderOffset":"15m"}),
    );
    let now = at.timestamp() - 3600;
    let plan = || notification_plan(&lock_db(&f.db).unwrap(), now).unwrap();
    assert_eq!(plan()["rows"][0]["id"], task["id"]);
    assert_eq!(plan()["rows"][0]["at"], at.timestamp() - 900);
    f.set("notifications.sound", "false");
    assert_eq!(plan()["sound"], false);
    f.set("notifications.enabled", "false");
    assert_eq!(plan()["rows"], json!([]));
    f.set("notifications.enabled", "true");
    f.edit("task:complete", task["id"].clone());
    assert_eq!(plan()["rows"], json!([]));
}

#[test]
fn language_changes_reminder_copy_only() {
    let f = Fixture::new();
    let due = "2040-06-05T09:00";
    let at = dates::due(due).unwrap().timestamp() - 3600;
    f.edit(
        "task:create",
        json!({"title":"Task due now","dueDate":due,"reminderOffset":"at_due"}),
    );
    f.set(crate::domain::DAILY_REMINDERS, r#"["11:00"]"#);
    let plan = || notification_plan(&lock_db(&f.db).unwrap(), at).unwrap();
    let english = plan();
    assert_eq!(english["language"], "en");
    f.set(crate::UI_LANGUAGE, "ru");
    let russian = plan();
    assert_eq!(russian["rows"][0]["title"], "Срок задачи наступил");
    assert_eq!(russian["rows"][0]["body"], "Task due now");
    assert_eq!(russian["rows"][1]["body"], "Проверьте список задач.");
    assert_eq!(english["rows"][0]["key"], russian["rows"][0]["key"]);
    assert_eq!(english["next"], russian["next"]);
}

#[test]
fn ambiguous_cloud_ids_do_not_cancel_or_import() {
    let f = Fixture::new();
    f.store.insert("before", "Original");
    f.sync();
    f.store.rows.borrow_mut().clear();
    for id in ["after1", "after2"] {
        f.store.insert(id, "Maybe original");
        f.store.rows.borrow_mut().get_mut(id).unwrap()["externalId"] = json!("cloud-before");
    }
    assert!(f.run(sync::Mode::Pull).is_err());
    let tasks = f.tasks();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["status"], "inbox");
    assert_eq!(tasks[0]["title"], "Original");
    assert_eq!(f.link_count(), 1);
}

#[test]
fn invalid_or_interrupted_read_cannot_mutate_tasks() {
    let f = Fixture::new();
    f.store.insert("phone", "Original");
    f.sync();
    let mut changed = false;
    assert!(sync::reconcile(
        &f.db,
        LIST,
        sync::Mode::Sync,
        &|_, _| Ok(json!([{"invalid":true}])),
        &mut changed,
        &|| false
    )
    .is_err());
    assert!(sync::reconcile(
        &f.db,
        LIST,
        sync::Mode::Sync,
        &|_, _| panic!("Native call after suspension"),
        &mut changed,
        &|| true
    )
    .is_err());
    f.set(sync::ENABLED, "false");
    assert!(sync::reconcile(
        &f.db,
        LIST,
        sync::Mode::Sync,
        &|_, _| panic!("Native call while disabled"),
        &mut changed,
        &|| false
    )
    .is_err());
    assert!(!changed);
    assert_eq!(f.link_count(), 1);
    assert_eq!(f.tasks().len(), 1);
}

#[test]
#[cfg(target_os = "macos")]
fn unbundled_native_probe() {
    // Exercise the real linked C ABI without requesting permission or accessing a Reminders account.
    let executable = std::env::current_exe().unwrap();
    if executable
        .ancestors()
        .any(|p| p.extension().is_some_and(|ext| ext == "app"))
    {
        return;
    }
    assert_eq!(
        native("notifications-probe", json!({})).unwrap()["status"],
        "denied"
    );
    for op in ["request", "calendar-request"] {
        assert!(native(op, json!({}))
            .unwrap_err()
            .to_string()
            .contains("Takt.app"));
    }
    assert_eq!(
        native("calendar-access", json!({})).unwrap()["authorized"],
        false
    );
}

#[test]
fn notification_roots_are_isolated() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    assert_eq!(notification_scope(a.path()), notification_scope(a.path()));
    assert_ne!(notification_scope(a.path()), notification_scope(b.path()));
}

#[test]
fn phone_rename_preserves_all_day_due() {
    let f = Fixture::new();
    f.edit(
        "task:create",
        json!({"title":"Due", "dueDate":"2040-01-03"}),
    );
    f.sync();
    f.store.rows.borrow_mut().get_mut("device-1").unwrap()["title"] = json!("Renamed");
    assert!(f.sync());
    assert_eq!(f.tasks()[0]["dueDate"], "2040-01-03");
}

#[test]
fn handles_spring_gap_and_fall_overlap() {
    if std::env::var("TZ").as_deref() != Ok("America/New_York") {
        return;
    }
    assert_eq!(
        dates::due("2026-03-08T02:30"),
        dates::due("2026-03-08T07:30:00Z")
    );
    assert_eq!(
        dates::due("2026-11-01T01:30"),
        dates::due("2026-11-01T05:30:00Z")
    );
}

#[test]
fn plans_multiple_local_times() {
    let f = Fixture::new();
    let now = dates::due("2040-06-05T08:00").unwrap().timestamp();
    let task = f.edit(
        "task:create",
        json!({
            "title":"Meeting", "dueDate":"2040-06-05", "recurrence":"daily",
            "reminderTimes":["17:00","10:00","10:00"]
        }),
    );
    assert_eq!(task["reminderTimes"], json!(["10:00", "17:00"]));
    f.set(crate::domain::DAILY_REMINDERS, r#"["09:00","16:00"]"#);
    let plan = || {
        notification_plan(&lock_db(&f.db).unwrap(), now).unwrap()["rows"]
            .as_array()
            .unwrap()
            .clone()
    };
    let rows = plan();
    assert_eq!(rows.len(), 5);
    let instants: Vec<_> = rows
        .iter()
        .filter(|row| row["id"] == task["id"])
        .map(|row| row["at"].as_i64().unwrap())
        .collect();
    assert_eq!(
        instants,
        ["09:00", "10:00", "17:00"].map(|time| dates::due(&format!("2040-06-05T{time}"))
            .unwrap()
            .timestamp())
    );
    assert_eq!(
        rows.iter().filter(|row| row["daily"].is_string()).count(),
        2
    );

    f.edit(
        "task:update",
        json!({"id":task["id"], "reminderTimes":["13:00"]}),
    );
    assert_eq!(plan().len(), 4);
    f.edit("task:complete", task["id"].clone());
    let after_completion = plan();
    assert_eq!(after_completion.len(), 4); // Two daily check-ins and both alerts on the successor.
    assert!(after_completion.iter().all(|row| row["id"] != task["id"]));
    assert!(f
        .tasks()
        .iter()
        .any(|t| t["dueDate"] == "2040-06-06" && t["reminderTimes"] == json!(["13:00"])));
    f.set("notifications.enabled", "false");
    assert!(plan().is_empty());
}

#[test]
fn repeated_reminders_keep_one_open_task() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Call", "reminderIntervalMinutes":120}),
    );
    assert_eq!(task["reminderIntervalMinutes"], 120);
    // The trigger starts when the insert reaches SQLite, possibly a second after createdAt.
    let at: i64 = lock_db(&f.db).unwrap().query_row(
        "SELECT started FROM reminder_rules WHERE task_id=? AND stopped IS NULL",
        [task["id"].as_str().unwrap()], |row| row.get(0),
    ).unwrap();
    let plan = notification_plan(&lock_db(&f.db).unwrap(), at).unwrap();
    assert_eq!(plan["rows"][0]["at"], at + 7200);
    assert_eq!(plan["rows"][1]["at"], at + 14400);
    f.edit("task:complete", task["id"].clone());
    assert_eq!(f.tasks().len(), 1);
    assert!(
        notification_plan(&lock_db(&f.db).unwrap(), at).unwrap()["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn actions_guard_slots_and_keep_the_cadence() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Call", "reminderIntervalMinutes":120}),
    );
    let mut db = lock_db(&f.db).unwrap();
    let start: i64 = db
        .query_row(
            "SELECT started FROM reminder_rules WHERE stopped IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let first = notification_plan(&db, start).unwrap()["rows"][0].clone();
    let at = first["at"].as_i64().unwrap();
    let mut action = first.clone();
    action["action"] = json!("30m");
    assert!(notifications::act(&mut db, &action, at).unwrap());
    assert!(!notifications::act(&mut db, &action, at + 1).unwrap());
    let rows = notification_plan(&db, at).unwrap()["rows"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(rows[0]["at"], at + 1800);
    assert!(rows[0]["period"].is_null());
    assert_eq!(rows[1]["at"], at + 7200);

    let mut second = rows[0].clone();
    second["action"] = json!("2h");
    assert!(notifications::act(&mut db, &second, at + 1800).unwrap());
    let rows = notification_plan(&db, at + 1800).unwrap();
    assert_eq!(rows["rows"][1]["at"], at + 9000);
    let mut third = rows["rows"][1].clone();
    third["action"] = json!("tomorrow");
    assert!(notifications::act(&mut db, &third, at + 9000).unwrap());
    let day = chrono::DateTime::from_timestamp(at + 9000, 0)
        .unwrap()
        .with_timezone(&chrono::Local)
        .date_naive()
        .succ_opt()
        .unwrap();
    let tomorrow = dates::due(&day.to_string()).unwrap().timestamp();
    let mut last =
        json!({"id":task["id"], "generation":first["generation"], "at":tomorrow,"action":"done"});
    assert!(notifications::act(&mut db, &last, tomorrow).unwrap());
    assert!(!notifications::act(&mut db, &last, tomorrow).unwrap());
    crate::domain::dispatch(&mut db, "task:reopen", &[task["id"].clone()]).unwrap();
    last["action"] = json!("2h");
    assert!(!notifications::act(&mut db, &last, tomorrow).unwrap());
    let reopened = notification_plan(&db, start).unwrap();
    assert_ne!(reopened["rows"][0]["generation"], first["generation"]);
    drop(db);
    f.edit("task:delete", task["id"].clone());
    assert!(
        notification_plan(&lock_db(&f.db).unwrap(), start).unwrap()["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn unconfirmed_history_survives_restart_and_long_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("takt.db");
    let mut db = Connection::open(&path).unwrap();
    crate::domain::initialize(&mut db).unwrap();
    let task = crate::domain::dispatch(
        &mut db,
        "task:create",
        &[json!({"title":"Review","reminderIntervalMinutes":120})],
    )
    .unwrap();
    let start: i64 = db
        .query_row(
            "SELECT started FROM reminder_rules WHERE task_id=?",
            [task["id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    let plan = notification_plan(&db, start).unwrap();
    let rows = plan["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 12);
    assert!(rows.iter().all(|r| r["period"] == 86400));
    let observation = json!([rows[0], rows[1]]);
    notifications::observe(&db, &observation).unwrap();
    drop(db);

    let mut db = Connection::open(&path).unwrap();
    crate::domain::initialize(&mut db).unwrap();
    notifications::observe(&db, &observation).unwrap();
    let later = start + 40 * 86400;
    let history = notifications::history(&db, later).unwrap();
    assert_eq!(history[0]["count"], 40 * 12 - 2);
    assert_eq!(notifications::history(&db, later).unwrap(), history);
    let next = notification_plan(&db, later).unwrap();
    assert_eq!(next["rows"][0]["key"], rows[0]["key"]);
    assert_eq!(next["rows"][0]["at"], later + 7200);
}

#[test]
fn planned_start_drives_reminders() {
    let f = Fixture::new();
    let plan = "2040-06-04T10:00";
    let at = dates::due(plan).unwrap().timestamp();
    let task = f.edit(
        "task:create",
        json!({"title":"Report","plannedDate":plan,
        "dueDate":"2040-06-08T17:00","reminderIntervalMinutes":120,
        "reminderRules":[{"kind":"daily","time":"11:00"}]}),
    );
    let id = task["id"].as_str().unwrap();
    let options = json!({"taskId":id,"view":"upcoming","limit":3});
    {
        let db = lock_db(&f.db).unwrap();
        let now = at - 90 * 86400;
        let signals = notifications::occurrences(&db, &options, now).unwrap();
        let times: Vec<_> = signals["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["at"].as_i64().unwrap())
            .collect();
        assert_eq!(times, [at, at + 3600, at + 7200]);
        assert_eq!(notification_plan(&db, now).unwrap()["rows"][0]["at"], at);
        assert!(notifications::cloud_repeats(&db, id, at - 86400)
            .unwrap()
            .contains(&at));
    }
    f.edit(
        "task:update",
        json!({"id":id,"plannedDate":"2040-06-05T12:15"}),
    );
    let new_start = dates::due("2040-06-05T12:15").unwrap().timestamp();
    assert_eq!(
        notifications::occurrences(&lock_db(&f.db).unwrap(), &options, at - 1).unwrap()["items"][0]
            ["at"],
        new_start
    );
    f.edit("task:complete", json!({"id":id}));
    assert!(
        notifications::occurrences(&lock_db(&f.db).unwrap(), &options, at).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn start_alert_follows_plan_edits() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Send invoice","plannedDate":"2040-06-04",
        "reminderRules":[{"kind":"planned"}]}),
    );
    let at = dates::due("2040-06-04T09:00").unwrap().timestamp();
    let id = task["id"].as_str().unwrap();
    {
        let db = lock_db(&f.db).unwrap();
        assert_eq!(
            notification_plan(&db, at - 86400).unwrap()["rows"][0]["at"],
            at
        );
        assert!(notifications::cloud_repeats(&db, id, at - 86400)
            .unwrap()
            .contains(&at));
    }
    f.edit("task:update", json!({"id":id,"plannedDate":null}));
    assert!(
        notification_plan(&lock_db(&f.db).unwrap(), at - 86400).unwrap()["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn due_and_interval_share_one_banner() {
    let f = Fixture::new();
    let due = "2040-06-05T10:00";
    let at = dates::due(due).unwrap().timestamp();
    let task = f.edit(
        "task:create",
        json!({"title":"Review","dueDate":due,"reminderIntervalMinutes":120,"recurrence":"daily"}),
    );
    let mut db = lock_db(&f.db).unwrap();
    let rows = notification_plan(&db, at - 3600).unwrap();
    let mut first = rows["rows"][0].clone();
    assert_eq!(first["at"], at);
    assert_eq!(rows["rows"][1]["at"], at + 7200);
    assert_eq!(notifications::history(&db, at).unwrap()[0]["count"], 1);
    first["action"] = json!("done");
    assert!(notifications::act(&mut db, &first, at).unwrap());
    assert!(!notifications::act(&mut db, &first, at).unwrap());
    let tasks = crate::domain::dispatch(&mut db, "task:list", &[json!({})]).unwrap();
    let next: Vec<_> = tasks
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["id"] != task["id"])
        .collect();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0]["reminderIntervalMinutes"], 120);
}

#[test]
fn check_ins_repeat_on_each_selected_weekday_at_local_times() {
    let f = Fixture::new();
    f.set(crate::domain::DAILY_REMINDERS, r#"["09:00","12:00"]"#);
    f.set("notifications.board_weekdays", "[1,7]");
    let now = dates::due("2030-04-01T10:00").unwrap().timestamp(); // Monday
    let db = lock_db(&f.db).unwrap();
    let plan = notification_plan(&db, now).unwrap();
    let rows = plan["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for (row, (key, weekday, date)) in rows.iter().zip([
        ("weekly.1.12:00", 1, "2030-04-01T12:00"),
        ("weekly.7.09:00", 7, "2030-04-07T09:00"),
        ("weekly.7.12:00", 7, "2030-04-07T12:00"),
        ("weekly.1.09:00", 1, "2030-04-08T09:00"),
    ]) {
        assert_eq!(row["key"], key);
        assert_eq!(row["weekday"], weekday);
        assert_eq!(row["at"], dates::due(date).unwrap().timestamp());
    }
}

#[test]
fn crowded_daily_checks_leave_room_for_an_imminent_task() {
    let f = Fixture::new();
    let at = dates::due("2040-06-05T08:01").unwrap().timestamp();
    let times: Vec<_> = (0..60).map(|m| format!("09:{m:02}")).collect();
    f.set(crate::domain::DAILY_REMINDERS, &json!(times).to_string());
    let task = f.edit(
        "task:create",
        json!({"title":"Early", "dueDate":"2040-06-05T08:01"}),
    );
    let plan = notification_plan(&lock_db(&f.db).unwrap(), at - 60).unwrap();
    assert_eq!(plan["rows"].as_array().unwrap().len(), 32);
    assert_eq!(plan["rows"][0]["id"], task["id"]);
}

#[test]
fn guarded_completion_leaves_snooze_available() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Parent", "reminderIntervalMinutes":120}),
    );
    f.edit(
        "task:create",
        json!({"parentId":task["id"], "title":"Child"}),
    );
    let mut db = lock_db(&f.db).unwrap();
    let started: i64 = db
        .query_row("SELECT started FROM reminder_rules", [], |r| r.get(0))
        .unwrap();
    let mut first = notification_plan(&db, started).unwrap()["rows"][0].clone();
    let at = first["at"].as_i64().unwrap();
    first["action"] = json!("done");
    assert!(notifications::act(&mut db, &first, at).is_err());
    assert_eq!(notifications::history(&db, at).unwrap(), json!([]));
    first["action"] = json!("30m");
    assert!(notifications::act(&mut db, &first, at).unwrap());
    for invalid in [json!(0), json!(-1), json!(10081), json!(1.5), json!("120")] {
        assert!(crate::domain::dispatch(
            &mut db,
            "task:update",
            &[json!({"id":task["id"],"reminderIntervalMinutes":invalid})]
        )
        .is_err());
    }
    drop(db);
    f.edit("task:cancel", task["id"].clone());
    assert!(
        notification_plan(&lock_db(&f.db).unwrap(), at).unwrap()["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn daily_cutoff_limits_slots() {
    let f = Fixture::new();
    let deadline = dates::due("2040-06-05T11:45").unwrap().to_rfc3339();
    f.edit(
        "task:create",
        json!({"title":"Practice","reminderRules":[
        {"kind":"daily","time":"10:00","until":deadline},
        {"kind":"daily","time":"11:45","until":deadline},
        {"kind":"daily","time":"20:00","until":deadline}]}),
    );
    let db = lock_db(&f.db).unwrap();
    let now = dates::due("2040-06-04T11:46").unwrap().timestamp();
    let plan = notification_plan(&db, now).unwrap();
    let times: Vec<_> = plan["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["at"].as_i64().unwrap())
        .collect();
    assert_eq!(
        times,
        ["2040-06-04T20:00", "2040-06-05T10:00"].map(|s| dates::due(s).unwrap().timestamp())
    );
    let page = notifications::occurrences(&db, &json!({"view":"upcoming"}), now).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), times.len());
    assert!(page["nextCursor"].is_null());
    assert!(
        notification_plan(&db, dates::due("2040-06-05T11:45").unwrap().timestamp()).unwrap()
            ["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn independent_reminder_slots() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Schedule", "dueDate":"2040-06-05T11:00",
        "reminderOffset":"1h","reminderTimes":["08:00"], "reminderRules":[
        {"kind":"before","minutes":4320},{"kind":"absolute","at":"2040-06-05T08:00"},
        {"kind":"weekly","weekdays":[5,1,3,1],"time":"10:00"},
        {"kind":"monthly","day":31,"time":"10:00"},{"kind":"daily","time":"07:00"}]}),
    );
    let now = dates::due("2040-06-01T22:00").unwrap().timestamp();
    let db = lock_db(&f.db).unwrap();
    let plan = notification_plan(&db, now).unwrap();
    let rows = plan["rows"].as_array().unwrap();
    let has = |at: &str| {
        rows.iter()
            .filter(|r| r["at"] == dates::due(at).unwrap().timestamp())
            .count()
    };
    assert_eq!(has("2040-06-02T11:00"), 1); // Three days before.
    assert_eq!(has("2040-06-04T10:00"), 1); // Monday.
    assert_eq!(has("2040-06-05T10:00"), 1); // Tuesday, one hour before.
    assert_eq!(has("2040-06-05T08:00"), 1); // Absolute and clock coincide.
    assert_eq!(has("2040-06-06T07:00"), 1);
    drop(db);
    f.edit("task:update",json!({"id":task["id"],"dueDate":null,"reminderRules":[{"kind":"monthly","day":31,"time":"10:00"}]}));
    let plan = notification_plan(&lock_db(&f.db).unwrap(), now).unwrap();
    assert_eq!(
        plan["next"][task["id"].as_str().unwrap()]["at"],
        dates::due("2040-07-31T10:00").unwrap().timestamp()
    );
    assert_eq!(plan["rows"], json!([]));
}

#[test]
fn invalid_command_cannot_confirm() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Snooze","reminderRules":[{"kind":"absolute","at":"2040-01-03T10:00"}]}),
    );
    let mut db = lock_db(&f.db).unwrap();
    let at = dates::due("2040-01-03T10:00").unwrap().timestamp();
    let plan = notification_plan(&db, at - 20).unwrap();
    let mut row = plan["rows"][0].clone();
    row["action"] = json!("30m");
    row["at"] = json!(at - 1);
    assert!(!notifications::snooze(&mut db, &row, at - 20).unwrap());
    assert_eq!(
        db.query_row("SELECT count(*) FROM reminder_receipts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    row["at"] = json!(at);
    assert!(notifications::snooze(&mut db, &row, at - 20).unwrap());
    assert_eq!(notifications::last_observed(&db).unwrap(), json!({}));
    assert!(!notifications::snooze(&mut db, &row, at - 10).unwrap());
    let after = notification_plan(&db, at - 10).unwrap();
    assert_eq!(after["next"][task["id"].as_str().unwrap()]["at"], at + 1800);
    assert_eq!(
        notifications::history(&db, at + 2000).unwrap()[0]["at"],
        at + 1800
    );
}

#[test]
fn alarms_merge_without_losing_clocks() {
    let f = Fixture::new();
    let task = f.edit("task:create",json!({"title":"Combined","dueDate":"2040-04-04T12:00",
        "reminderOffset":"1h","reminderRules":[{"kind":"daily","time":"07:00"},{"kind":"before","minutes":4320}],
        "reminderTimes":["10:00"]}));
    f.sync();
    let clock = dates::due("2040-04-04T10:00").unwrap().timestamp();
    let extra = dates::due("2040-04-05T08:00").unwrap().timestamp();
    let id = task["id"].clone();
    {
        let mut rows = f.store.rows.borrow_mut();
        let row = rows.get_mut("device-1").unwrap();
        let actual = row["alarms"].as_array().unwrap();
        for expected in [
            json!({"epoch":clock}),
            json!({"minutes":60}),
            json!({"minutes":4320}),
        ] {
            assert!(actual.contains(&expected));
        }
        assert_eq!(actual.len(), 3);
        row["alarms"] = json!([{"epoch":clock},{"minutes":4320},{"epoch":extra}]);
    }
    f.edit("task:update", json!({"id":id,"title":"Local rename"}));
    assert!(f.sync());
    let result = f.edit("task:get", id.clone());
    assert_eq!(result["reminderOffset"], "off");
    assert_eq!(result["reminderTimes"], json!(["10:00"]));
    assert_eq!(result["reminderRules"].as_array().unwrap().len(), 3);
    assert!(!f.sync());
    f.edit(
        "task:update",
        json!({"id":id,"reminderRules":[],"reminderTimes":[]}),
    );
    f.sync();
    assert_eq!(f.store.rows.borrow()["device-1"]["alarms"], json!([]));
}

#[test]
fn overlapping_intervals_count_once() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Interval", "reminderIntervalMinutes":120,
        "reminderRules":[{"kind":"interval","minutes":180},{"kind":"interval","minutes":240}]}),
    );
    let db = lock_db(&f.db).unwrap();
    let start: i64 = db
        .query_row(
            "SELECT started FROM reminder_rules WHERE task_id=?",
            [task["id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    let plan = notification_plan(&db, start).unwrap();
    let rows = plan["rows"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .take(4)
            .map(|r| r["at"].as_i64().unwrap() - start)
            .collect::<Vec<_>>(),
        [7200, 10800, 14400, 21600]
    );
    assert_eq!(
        notifications::history(&db, start + 6 * 3600).unwrap()[0]["count"],
        4
    );
}

#[test]
fn unchanged_interval_retains_phase() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Schedule", "reminderIntervalMinutes":120}),
    );
    let id = task["id"].as_str().unwrap();
    let now = chrono::Utc::now().timestamp();
    // Simulate adding a second interval ten minutes after the first was enabled.
    lock_db(&f.db)
        .unwrap()
        .execute(
            "UPDATE reminder_rules SET started=? WHERE task_id=?",
            rusqlite::params![now - 600, id],
        )
        .unwrap();
    f.edit(
        "task:update",
        json!({"id":id,"reminderRules":[{"kind":"interval","minutes":240}]}),
    );
    let db = lock_db(&f.db).unwrap();
    let new_start: i64 = db
        .query_row(
            "SELECT started FROM reminder_rules WHERE task_id=? AND stopped IS NULL",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let plan = notification_plan(&db, now).unwrap();
    assert_eq!(plan["next"][id]["at"], now - 600 + 7200);
    assert!(plan["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["at"] == new_start + 14400));
}

#[test]
fn cloud_signals_are_separate() {
    let f = Fixture::new();
    f.set(sync::FILTER, "all");
    let task = f.edit(
        "task:create",
        json!({"title":"Study","reminderIntervalMinutes":120}),
    );
    let id = &task["id"];
    f.sync();
    let signals = || -> BTreeMap<i64, String> {
        f.store
            .rows
            .borrow()
            .iter()
            .filter_map(|(rid, row)| Some((row["signalAt"].as_i64()?, rid.clone())))
            .collect()
    };
    let initial = signals();
    assert_eq!(initial.len(), 32);
    let clocks: Vec<_> = initial.keys().copied().collect();
    assert!(clocks.windows(2).all(|p| p[1] - p[0] == 7200));
    // Simulate an existing profile whose old iCloud reminder kept only some of its alarms.
    let old: Vec<_> = clocks.iter().map(|at| json!({"epoch":at})).collect();
    f.store
        .rows
        .borrow_mut()
        .retain(|_, row| row["signalAt"].is_null());
    f.store.rows.borrow_mut().get_mut("device-1").unwrap()["alarms"] = json!(&old[1..3]);
    lock_db(&f.db)
        .unwrap()
        .execute(
            "UPDATE reminders_mapping SET alarm_snapshot=?",
            [json!({"fixed":[],"rolling":old}).to_string()],
        )
        .unwrap();
    f.run(sync::Mode::Pull).unwrap();
    f.sync();
    let migrated = signals();
    assert_eq!(migrated.keys().copied().collect::<Vec<_>>(), clocks);
    assert_eq!(f.store.rows.borrow()["device-1"]["alarms"], json!([]));
    let first = &migrated[&clocks[0]];
    let second = &migrated[&clocks[1]];
    let row = f.store.rows.borrow()[first].clone();
    assert!(row["dueDate"].is_string());
    assert_eq!(row["alarms"], json!([{"epoch":clocks[0]}]));
    // Removing or checking a single entry must not recreate it or close its source task.
    f.store.rows.borrow_mut().remove(first);
    f.store.rows.borrow_mut().get_mut(second).unwrap()["isCompleted"] = true.into();
    f.sync();
    f.sync();
    assert_eq!(signals().len(), 31);
    assert_eq!(f.tasks().len(), 1);
    assert_eq!(f.edit("task:get", id.clone())["status"], "inbox");
    f.edit(
        "task:update",
        json!({"id":id,"reminderIntervalMinutes":null}),
    );
    f.sync();
    assert_eq!(signals().len(), 1);
    assert_eq!(f.store.rows.borrow()[second]["isCompleted"], true);
}

#[test]
fn cloud_signals_follow_source() {
    let owner = Fixture::new();
    owner.set(sync::FILTER, "all");
    let task = owner.edit(
        "task:create",
        json!({"title":"Study","reminderIntervalMinutes":120}),
    );
    owner.sync();
    let before = owner.store.rows.borrow().clone();
    let peer = Fixture::new();
    peer.set(sync::FILTER, "all");
    *peer.store.rows.borrow_mut() = before.clone();
    peer.sync();
    peer.sync();
    assert_eq!(peer.tasks().len(), 1);
    assert_eq!(*peer.store.rows.borrow(), before);

    let id = task["id"].clone();
    owner.edit("task:update", json!({"id":id,"title":"Practice"}));
    owner.sync();
    assert!(owner
        .store
        .rows
        .borrow()
        .values()
        .all(|r| r["title"] == "Practice"));
    owner.edit("task:complete", id);
    owner.sync();
    assert_eq!(owner.store.rows.borrow().len(), 1);
    assert_eq!(owner.store.rows.borrow()["device-1"]["isCompleted"], true);
}

#[test]
fn signal_retry_after_schedule_edit() {
    let f = Fixture::new();
    f.set(sync::FILTER, "all");
    let task = f.edit(
        "task:create",
        json!({"title":"Study","reminderIntervalMinutes":120}),
    );
    // The device saved a signal before the bridge could confirm the write.
    let result = sync::reconcile(
        &f.db,
        LIST,
        sync::Mode::Sync,
        &|op, fields| {
            let signal = op == "create" && fields["signalAt"].is_i64();
            let reply = f.store.call(op, fields)?;
            if signal {
                bail!("interrupted");
            }
            Ok(reply)
        },
        &mut false,
        &|| false,
    );
    assert!(result.is_err());
    assert_eq!(f.store.rows.borrow().len(), 2);
    f.edit(
        "task:update",
        json!({"id":task["id"], "reminderIntervalMinutes":null}),
    );
    f.sync();
    assert_eq!(f.store.rows.borrow().len(), 1);
    assert_eq!(f.link_count(), 1);
}

#[test]
fn legacy_alarms_keep_generation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE __drizzle_migrations(id INTEGER PRIMARY KEY,hash TEXT NOT NULL,created_at NUMERIC)").unwrap();
    for &(stamp, hash, sql) in crate::migrations::MIGRATIONS
        .iter()
        .take_while(|m| m.0 < 1796515200000)
    {
        db.execute_batch(sql).unwrap();
        db.execute(
            "INSERT INTO __drizzle_migrations(hash,created_at) VALUES(?,?)",
            rusqlite::params![hash, stamp],
        )
        .unwrap();
    }
    db.execute_batch("INSERT INTO tasks(id,title,due_date,reminder_offset,reminder_times) VALUES('legacy','Old deadline','2040-04-04','1h','[\"10:00\"]');
        INSERT INTO reminder_receipts(rule_id,at) SELECT id,12345 FROM reminder_rules WHERE task_id='legacy';").unwrap();
    let id: String = db
        .query_row("SELECT id FROM reminder_rules", [], |r| r.get(0))
        .unwrap();
    crate::domain::initialize(&mut db).unwrap();
    let at = dates::due("2040-04-04T07:00").unwrap().timestamp();
    let rows = notification_plan(&db, at).unwrap()["rows"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["generation"], id);
    assert_eq!(
        rows[0]["at"],
        dates::due("2040-04-04T10:00").unwrap().timestamp()
    );
    assert_eq!(notifications::last_observed(&db).unwrap()["legacy"], 12345);
}

#[test]
fn occurrence_pages_and_snooze() {
    let f = Fixture::new();
    let task = f.edit("task:create", json!({"title":"Two signals","dueDate":"2040-06-05",
        "reminderTimes":["09:00","18:00"],"reminderRules":[{"kind":"absolute","at":"2040-06-05T09:00"}]}));
    let second = f.edit(
        "task:create",
        json!({"title":"Same time","dueDate":"2040-06-05T18:00"}),
    );
    let mut db = lock_db(&f.db).unwrap();
    let morning = dates::due("2040-06-05T09:00").unwrap().timestamp();
    let night = dates::due("2040-06-05T18:00").unwrap().timestamp();
    let args = json!({"taskId":task["id"], "view":"upcoming"});
    let future = notifications::occurrences(&db, &args, morning - 1).unwrap();
    assert_eq!(future["items"].as_array().unwrap().len(), 2);
    assert_eq!(future["items"][0]["at"], morning);
    assert_eq!(future["items"][0]["state"], "planned");
    assert_eq!(future["items"][1]["at"], night);
    assert!(future["nextCursor"].is_null());
    let signal = &future["items"][0]["signal"];
    let snooze = json!({"signal":signal, "action":"2h"});
    assert!(notifications::snooze(&mut db, &snooze, morning).unwrap());
    assert!(!notifications::snooze(&mut db, &snooze, morning + 1).unwrap());
    let wrong = signal
        .as_str()
        .unwrap()
        .replace(&morning.to_string(), &(morning + 1).to_string());
    assert!(
        !notifications::snooze(&mut db, &json!({"signal":wrong,"action":"30m"}), morning).unwrap()
    );
    let plan = notification_plan(&db, morning).unwrap();
    let row = plan["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == second["id"])
        .unwrap();
    notifications::observe(&db, &json!([row])).unwrap();
    let mut args = json!({"limit":1});
    let mut items = vec![];
    loop {
        let page = notifications::occurrences(&db, &args, night).unwrap();
        items.extend(page["items"].as_array().unwrap().iter().cloned());
        args["cursor"] = page["nextCursor"].clone();
        if args["cursor"].is_null() {
            break;
        }
        assert!(items.len() < 5);
    }
    assert_eq!(items.len(), 4);
    assert_eq!(items[0]["at"], night);
    assert_eq!(items[1]["at"], night);
    assert_ne!(items[0]["signal"], items[1]["signal"]);
    assert_eq!(
        items.iter().find(|r| r["taskId"] == second["id"]).unwrap()["state"],
        "delivered"
    );
    assert_eq!(items[2]["at"], morning + 7200);
    assert_eq!(items[2]["state"], "unconfirmed");
    assert_eq!(items[3]["snoozeUntil"], morning + 7200);
    assert_eq!(items[3]["state"], "snoozed");
    assert_eq!(items[3]["actionable"], false);
    assert_eq!(items[3]["signal"], *signal);
    drop(db);
    f.edit("task:cancel", task["id"].clone());
    let mut db = lock_db(&f.db).unwrap();
    let stale = json!({"signal":future["items"][1]["signal"], "action":"30m"});
    assert!(!notifications::snooze(&mut db, &stale, night).unwrap());
}

#[test]
fn dense_occurrence_cursor() {
    let f = Fixture::new();
    f.edit(
        "task:create",
        json!({"title":"Dense","reminderIntervalMinutes":1,
        "reminderRules":[{"kind":"interval","minutes":3}]}),
    );
    let db = lock_db(&f.db).unwrap();
    let started: i64 = db
        .query_row("SELECT started FROM reminder_rules", [], |r| r.get(0))
        .unwrap();
    let later = started + 60 * 10_000_000;
    let page = notifications::occurrences(&db, &json!({"limit":2}), later).unwrap();
    assert_eq!(page["items"][0]["at"], later);
    assert_eq!(page["items"][1]["at"], later - 60);
    let next = notifications::occurrences(
        &db,
        &json!({"limit":2,"cursor":page["nextCursor"]}),
        later + 120,
    )
    .unwrap();
    assert_eq!(next["items"][0]["at"], later - 120);
    for invalid in [
        json!({"limit":0}),
        json!({"limit":101}),
        json!({"cursor":"nope"}),
        json!({"view":"all"}),
    ] {
        assert!(notifications::occurrences(&db, &invalid, later).is_err());
    }
}

#[test]
fn window_pause_and_resume() {
    let f = Fixture::new();
    let epoch = |s: &str| dates::due(s).unwrap().timestamp();
    let friday = epoch("2040-06-08T11:00");
    let monday = epoch("2040-06-11T10:00");
    let until = epoch("2040-06-11T13:00");
    let stamp = chrono::DateTime::from_timestamp(until, 0)
        .unwrap()
        .to_rfc3339();
    let window = json!({"start":"10:00","end":"18:00","weekdays":[1,2,3,4,5]});
    let task = f.edit(
        "task:create",
        json!({"title":"Working hours","plannedDate":"2040-06-08T11:00",
        "reminderIntervalMinutes":120,"reminderIntervalWindow":window,
        "reminderRules":[{"kind":"absolute","at":"2040-06-10T09:00"}]}),
    );
    let id = task["id"].as_str().unwrap();
    let signals = |now| {
        let db = lock_db(&f.db).unwrap();
        let page =
            notifications::occurrences(&db, &json!({"view":"upcoming","taskId":id,"limit":8}), now)
                .unwrap();
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["at"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(task["reminderIntervalWindow"], window);
    assert_eq!(
        &signals(friday - 90000)[..6],
        &[
            friday + 3600,
            friday + 10800,
            friday + 18000,
            friday + 25200,
            epoch("2040-06-10T09:00"),
            monday
        ]
    );
    f.edit("task:update", json!({"id":id,"reminderPausedUntil":stamp}));
    assert_eq!(signals(friday)[0], monday + 4 * 3600);
    {
        let db = lock_db(&f.db).unwrap();
        assert_eq!(notifications::history(&db, until).unwrap(), json!([]));
        assert_eq!(
            notifications::occurrences(&db, &json!({"view":"history","taskId":id}), until).unwrap()
                ["items"],
            json!([])
        );
        let plan = notification_plan(&db, friday).unwrap();
        assert_eq!(plan["next"][id]["at"], monday + 4 * 3600);
        assert!(plan["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["at"].as_i64().unwrap() >= until && r["period"].is_null()));
        assert_eq!(
            notifications::cloud_repeats(&db, id, friday)
                .unwrap()
                .first()
                .copied(),
            Some(monday + 4 * 3600)
        );
    }
    f.edit("task:update", json!({"id":id,"reminderPausedUntil":null}));
    assert_eq!(signals(friday)[0], friday + 3600);
}

#[test]
fn window_skips_dst_gap_and_fold() {
    if std::env::var("TZ").as_deref() != Ok("America/New_York") {
        return;
    }
    let f = Fixture::new();
    let task = f.edit("task:create", json!({"title":"DST",
        "reminderRules":[{"kind":"interval","minutes":60,"window":{"start":"01:30","end":"03:30","weekdays":[7]}}]}));
    let epoch = |s: &str| dates::due(s).unwrap().timestamp();
    for (day, instants) in [
        ("2027-03-14", vec!["06:30", "07:30"]),
        ("2027-11-07", vec!["05:30", "07:30", "08:30"]),
    ] {
        let start = epoch(&format!("{day}T00:00"));
        let end = epoch(&format!("{day}T23:59"));
        let db = lock_db(&f.db).unwrap();
        let signals =
            notifications::occurrences(&db, &json!({"view":"upcoming","taskId":task["id"]}), start)
                .unwrap();
        let times: Vec<_> = signals["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["at"].as_i64().unwrap())
            .take_while(|at| *at <= end)
            .collect();
        assert_eq!(
            times,
            instants
                .iter()
                .map(|clock| epoch(&format!("{day}T{clock}:00Z")))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn pause_preserves_cloud_rules() {
    let f = Fixture::new();
    let fixed = json!({"kind":"absolute","at":"2040-06-10T09:00:00Z"});
    let task = f.edit(
        "task:create",
        json!({"title":"Phone pause","dueDate":"2040-06-11T10:00:00Z",
        "reminderOffset":"1h","reminderRules":[fixed]}),
    );
    let id = &task["id"];
    f.sync();
    f.edit(
        "task:update",
        json!({"id":id,"reminderPausedUntil":"2040-06-12T00:00:00Z"}),
    );
    f.sync();
    assert_eq!(f.store.rows.borrow()["device-1"]["alarms"], json!([]));
    let later = json!({"epoch":dates::due("2040-06-15T00:00:00Z").unwrap().timestamp()});
    f.store.rows.borrow_mut().get_mut("device-1").unwrap()["alarms"] = json!([later]);
    f.sync();
    let paused = f.edit("task:get", id.clone());
    assert_eq!(paused["reminderOffset"], "1h");
    assert!(paused["reminderRules"].as_array().unwrap().contains(&fixed));
    f.edit("task:update", json!({"id":id,"reminderPausedUntil":null}));
    f.sync();
    assert_eq!(
        f.store.rows.borrow()["device-1"]["alarms"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn pause_keeps_undated_phase() {
    let f = Fixture::new();
    let task = f.edit(
        "task:create",
        json!({"title":"Phase","reminderIntervalMinutes":120}),
    );
    let id = &task["id"];
    let now = chrono::Utc::now().timestamp();
    let step = 120 * 60;
    let origin = now - step + 3500;
    lock_db(&f.db)
        .unwrap()
        .execute(
            "UPDATE reminder_rules SET started=? WHERE task_id=?",
            rusqlite::params![origin, id.as_str()],
        )
        .unwrap();
    let until = chrono::DateTime::from_timestamp(now + 2 * step, 0)
        .unwrap()
        .to_rfc3339();
    f.edit("task:update", json!({"id":id,"reminderPausedUntil":until}));
    let next = |clock| {
        notification_plan(&lock_db(&f.db).unwrap(), clock).unwrap()["next"][id.as_str().unwrap()]
            ["at"]
            .as_i64()
            .unwrap()
    };
    assert_eq!(next(now), origin + 3 * step);
    f.edit("task:update", json!({"id":id,"reminderPausedUntil":null}));
    assert_eq!(next(now), origin + step);
}

#[test]
fn window_keeps_weekly_banner() {
    let f = Fixture::new();
    let task = f.edit("task:create", json!({
        "title":"Mixed", "plannedDate":"2040-06-04T10:00", "reminderIntervalMinutes":10,
        "reminderRules":[{"kind":"interval","minutes":10,"window":{"start":"10:00","end":"18:00","weekdays":[1,2,3,4,5]}},
            {"kind":"weekly","weekdays":[7],"time":"09:23"}]
    }));
    let now = dates::due("2040-06-04T09:59").unwrap().timestamp();
    let sunday = dates::due("2040-06-10T09:23").unwrap().timestamp();
    let plan = notification_plan(&lock_db(&f.db).unwrap(), now).unwrap();
    assert!(plan["rows"].as_array().unwrap().iter().any(|r| r["id"] == task["id"] && r["at"] == sunday));
}
