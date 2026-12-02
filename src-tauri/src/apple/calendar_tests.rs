use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

const CAL: &str = "takt-icloud";
const ACCOUNT: &str = "icloud";

#[derive(Default)]
struct Cloud {
    rows: RefCell<BTreeMap<String, Value>>,
    writes: Cell<u32>,
    uncertain: Cell<bool>,
    revoked: Cell<bool>,
    moved: Cell<bool>,
}

impl Cloud {
    fn insert(&self, id: &str, title: &str) {
        self.rows.borrow_mut().insert(id.into(),json!({"id":id,"externalId":format!("cloud-{id}"),"title":title,"dueDate":"2027-01-03T10:00:00+00:00",
            "start":"2027-01-03T10:00:00Z","end":"2027-01-03T12:15:00Z","allDay":false,"recurring":false,"modified":"v"}));
    }
    fn call(&self, op: &str, input: Value) -> Result<Value> {
        match op {
            "calendar-access" => return Ok(json!({"authorized":!self.revoked.get()})),
            "calendar-unwatch" => return Ok(Value::Null),
            _ => ensure!(!self.revoked.get(), "access revoked"),
        }
        if op == "calendar-ensure" {
            ensure!(
                input["calendarId"] == CAL || input["attach"] == true,
                "missing calendar"
            );
            return Ok(json!({"calendarId":CAL,"sourceId":ACCOUNT,"sourceTitle":"iCloud"}));
        }
        ensure!(input["calendarId"] == CAL, "outside dedicated calendar");
        let mut rows = self.rows.borrow_mut();
        match op {
            "calendar-snapshot" => {
                let start = chrono::DateTime::parse_from_rfc3339(crate::field(&input, "start")?)?;
                let end = chrono::DateTime::parse_from_rfc3339(crate::field(&input, "end")?)?;
                Ok(json!(rows
                    .values()
                    .filter(|v| {
                        let s = chrono::DateTime::parse_from_rfc3339(v["start"].as_str().unwrap())
                            .unwrap();
                        start <= s && s < end
                    })
                    .collect::<Vec<_>>()))
            }
            "calendar-find" => {
                if self.moved.get() {
                    return Ok(json!({"state":"moved"}));
                }
                Ok(rows
                    .values()
                    .find(|r| {
                        r["id"] == input["eventId"]
                            || r["externalId"] == input["externalId"]
                            || (r["taskUrl"].is_string() && r["taskUrl"] == input["taskUrl"])
                    })
                    .map(|r| json!({"state":"found","event":r}))
                    .unwrap_or_else(|| json!({"state":"missing"})))
            }
            "calendar-write" => {
                self.writes.set(self.writes.get() + 1);
                let id = input["eventId"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("created-{}", self.writes.get()));
                if let Some(old) = rows.get(&id) {
                    ensure!(
                        old["modified"] == input["modified"],
                        "concurrent Calendar edit"
                    );
                }
                let at = chrono::DateTime::parse_from_rfc3339(crate::field(&input, "start")?)?
                    .with_timezone(&chrono::Local);
                let due = if input["allDay"] == true {
                    at.date_naive().to_string()
                } else {
                    at.to_rfc3339()
                };
                let event = json!({"id":id,"externalId":format!("cloud-{id}"),"title":input["title"],"taskUrl":input["taskUrl"],"dueDate":due,"start":input["start"],"end":input["end"],
                    "allDay":input["allDay"],"recurring":false,"modified":self.writes.get().to_string()});
                rows.insert(id, event.clone());
                if self.uncertain.replace(false) {
                    Ok(json!({"unconfirmed":true}))
                } else {
                    Ok(event)
                }
            }
            "calendar-delete" => {
                let id = crate::field(&input, "eventId")?;
                ensure!(
                    rows.get(id)
                        .is_some_and(|e| e["modified"] == input["modified"]),
                    "stale delete"
                );
                rows.remove(id);
                Ok(Value::Null)
            }
            _ => bail!("unexpected operation {op}"),
        }
    }
}

struct Profile {
    db: Mutex<Connection>,
    cloud: Cloud,
}
impl Profile {
    fn new() -> Self {
        let mut db = Connection::open_in_memory().unwrap();
        crate::domain::initialize(&mut db).unwrap();
        let p = Self {
            db: Mutex::new(db),
            cloud: Cloud::default(),
        };
        p.toggle(true);
        p
    }
    fn toggle(&self, on: bool) {
        calendar::handle(
            &self.db,
            "calendar:toggle",
            &[json!(on), json!(ACCOUNT)],
            &|op, i| self.cloud.call(op, i),
        )
        .unwrap();
    }
    fn run(&self) -> Result<bool> {
        self.run_mode(calendar::Mode::Automatic)
    }
    fn run_mode(&self, mode: calendar::Mode) -> Result<bool> {
        let mut changed = false;
        calendar::reconcile(
            &self.db,
            &|op, i| self.cloud.call(op, i),
            &|| false,
            &mut changed,
            "2026-12-01T10:00:00Z".parse().unwrap(),
            mode,
        )?;
        Ok(changed)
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
    fn status(&self) -> Value {
        calendar::handle(&self.db, "calendar:get-status", &[], &|op, i| {
            self.cloud.call(op, i)
        })
        .unwrap()
    }
}

#[test]
fn syncs_deadlines_merges_edits_and_preserves_duration() {
    let p = Profile::new();
    p.cloud.insert("phone", "Original");
    assert!(p.run().unwrap());
    let id = p.tasks()[0]["id"].clone();
    assert_eq!(p.tasks()[0]["dueDate"], "2027-01-03T10:00:00+00:00");
    p.edit(
        "task:update",
        json!({"id":id,"dueDate":"2042-06-10T09:00:00Z","body":"Private notes"}),
    );
    p.cloud.rows.borrow_mut().get_mut("phone").unwrap()["title"] = json!("Remote title");
    assert!(p.run().unwrap());
    let event = p.cloud.rows.borrow()["phone"].clone();
    assert_eq!(event["end"], "2042-06-10T11:15:00+00:00");
    let stored = p.tasks().remove(0);
    assert_eq!(stored["title"], "Remote title");
    assert_eq!(stored["body"], "Private notes");
    p.edit("task:update", json!({"id":id,"title":"Local wins"}));
    p.cloud.rows.borrow_mut().get_mut("phone").unwrap()["title"] = json!("Parallel change");
    assert!(!p.run().unwrap());
    assert_eq!(p.cloud.rows.borrow()["phone"]["title"], "Local wins");
    p.cloud.rows.borrow_mut().remove("phone");
    assert!(p.run().unwrap());
    assert!(p.tasks()[0]["dueDate"].is_null());
    assert_eq!(p.status()["syncedCount"], 0);
}

#[test]
fn recovers_creates_and_honors_completion_disable_and_account_loss() {
    let p = Profile::new();
    let task = p.edit(
        "task:create",
        json!({"title":"Date only","dueDate":"2049-05-04"}),
    )["id"]
        .clone();
    p.cloud.uncertain.set(true);
    assert!(p.run().is_err());
    let id = task.as_str().unwrap();
    let pending = task_sync_status(&lock_db(&p.db).unwrap(), "calendar", id).unwrap();
    assert_eq!(pending["unconfirmed"], true);
    assert_eq!(pending["localChangePending"], true);
    assert!(pending["lastError"].is_string());
    assert_eq!(p.cloud.writes.get(), 1);
    p.run().unwrap();
    let recovered = task_sync_status(&lock_db(&p.db).unwrap(), "calendar", id).unwrap();
    assert_eq!(recovered["remoteId"], "created-1");
    assert_eq!(recovered["localChangePending"], false);
    assert!(recovered["lastError"].is_null());
    assert_eq!(p.cloud.writes.get(), 1);
    assert_eq!(p.cloud.rows.borrow()["created-1"]["allDay"], true);
    p.toggle(false);
    assert!(p.run().is_err());
    assert_eq!(p.cloud.rows.borrow().len(), 1);
    p.toggle(true);
    p.cloud.revoked.set(true);
    assert!(p.run().is_err());
    assert_eq!(p.tasks()[0]["dueDate"], "2049-05-04");
    p.cloud.revoked.set(false);
    p.cloud.moved.set(true);
    assert!(p.run().is_err());
    assert_eq!(p.tasks()[0]["dueDate"], "2049-05-04");
    p.cloud.moved.set(false);
    p.edit("task:complete", task);
    p.run().unwrap();
    assert!(p.cloud.rows.borrow().is_empty());
}

#[test]
fn stable_cloud_id_and_series_do_not_duplicate_tasks() {
    let p = Profile::new();
    p.cloud.insert("series", "Daily");
    p.cloud.rows.borrow_mut().get_mut("series").unwrap()["recurring"] = json!(true);
    p.cloud.insert("original", "First device's external event");
    p.run().unwrap();
    let first = p.tasks();
    let uuid = cloud_task_id("event", None, Some("cloud-original")).unwrap();
    assert_eq!(p.status()["skippedRecurring"], 1);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["id"], uuid);
    // On another Mac Reminders can arrive first with a mirror's explicit UUID.
    let second = Profile::new();
    let _ = crate::domain::import_apple_task(
        &lock_db(&second.db).unwrap(),
        &json!({"title":"Mirror","dueDate":"2027-01-03T10:00:00+00:00"}),
        Some(&uuid),
    )
    .unwrap();
    second.cloud.insert("other-device-id", "Calendar");
    second
        .cloud
        .rows
        .borrow_mut()
        .get_mut("other-device-id")
        .unwrap()["externalId"] = json!("cloud-original");
    second.run().unwrap();
    assert_eq!(second.tasks().len(), 1);
    assert_eq!(second.tasks()[0]["id"], uuid);
    assert_eq!(second.cloud.writes.get(), 0);
    second
        .cloud
        .rows
        .borrow_mut()
        .get_mut("other-device-id")
        .unwrap()["externalId"] = json!("unrelated");
    assert!(second.run().is_err());
    assert_eq!(second.tasks().len(), 1);
}

#[test]
fn explicit_sync_recovers_a_crash_before_eventkit_commit() {
    let p = Profile::new();
    let task = p.edit(
        "task:create",
        json!({"title":"Date only","dueDate":"2040-01-03"}),
    )["id"]
        .clone();
    let base = json!({"title":"Date only","dueDate":"2040-01-03","start":"2040-01-03T00:00:00Z","end":"2040-01-04T00:00:00Z","allDay":true});
    p.db.lock()
        .unwrap()
        .execute(
            "INSERT INTO calendar_links(task_id,baseline) VALUES (?,?)",
            rusqlite::params![task.as_str(), base.to_string()],
        )
        .unwrap();
    assert!(p.run().is_err());
    assert!(p.cloud.rows.borrow().is_empty());
    p.run_mode(calendar::Mode::RetryPending).unwrap();
    assert_eq!(p.cloud.rows.borrow().len(), 1);
    assert_eq!(p.status()["syncedCount"], 1);
    // If the user removed the deadline during the crash window, release the pending record without creating.
    p.cloud.rows.borrow_mut().clear();
    p.db.lock()
        .unwrap()
        .execute("UPDATE calendar_links SET event_id=NULL", [])
        .unwrap();
    p.edit("task:update", json!({"id":task,"dueDate":null}));
    p.run().unwrap();
    assert!(p.cloud.rows.borrow().is_empty());
    assert_eq!(
        p.db.lock()
            .unwrap()
            .query_row("SELECT count(*) FROM calendar_links", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn recurring_occurrences_sync_individually() {
    let p = Profile::new();
    for (key, day) in [
        ("takt-occ/a/1", "2026-12-01"),
        ("takt-occ/a/2", "2026-12-02"),
        ("takt-occ/a/3", "2027-01-03"),
    ] {
        p.cloud.insert(key, "Standup");
        let mut rows = p.cloud.rows.borrow_mut();
        let event = rows.get_mut(key).unwrap();
        event["start"] = json!(format!("{day}T10:00:00Z"));
        event["end"] = json!(format!("{day}T10:30:00Z"));
        event["dueDate"] = event["start"].clone();
        event["occurrence"] = true.into();
        event["recurring"] = true.into();
    }
    assert!(p.run().unwrap());
    assert_eq!(p.tasks().len(), 2);
    assert!(!p.run().unwrap());
    let id = cloud_task_id("event", None, Some("cloud-takt-occ/a/2")).unwrap();
    p.edit("task:complete", json!(id));
    p.run().unwrap();
    assert!(!p.cloud.rows.borrow().contains_key("takt-occ/a/2"));
    assert!(p.cloud.rows.borrow().contains_key("takt-occ/a/1"));
    assert!(p.cloud.rows.borrow().contains_key("takt-occ/a/3"));
}

#[test]
fn moved_slot_keeps_task_id() {
    let p = Profile::new();
    let cloud_key = "takt-occ/master/2026-12-02T10:00:00Z";
    let legacy_key = "takt-occ/exception/2026-12-02T10:00:00Z";
    for (id, day) in [("before", 1), ("middle", 2), ("after", 3)] {
        p.cloud.insert(id, "Same series");
        let mut rows = p.cloud.rows.borrow_mut();
        let event = rows.get_mut(id).unwrap();
        event["start"] = json!(format!("2026-12-{day:02}T10:00:00Z"));
        event["end"] = json!(format!("2026-12-{day:02}T10:30:00Z"));
        event["dueDate"] = event["start"].clone();
        event["occurrence"] = true.into();
        event["recurring"] = true.into();
        if id == "middle" {
            event["externalId"] = json!(legacy_key);
        }
    }
    p.run().unwrap();
    let original = p.tasks();
    let id = cloud_task_id("event", None, Some(legacy_key)).unwrap();
    p.edit(
        "task:update",
        json!({"id":id, "body":"Local notes survive a move"}),
    );
    // This profile had saved the detached raw external ID with an older Takt version.
    let mut moved = p.cloud.rows.borrow_mut().remove("middle").unwrap();
    moved["id"] = json!("resolved-slot");
    moved["externalId"] = json!(cloud_key);
    moved["legacyExternalId"] = json!(legacy_key);
    moved["start"] = json!("2026-12-04T11:00:00Z");
    moved["end"] = json!("2026-12-04T11:30:00Z");
    moved["dueDate"] = moved["start"].clone();
    moved["title"] = json!("Moved on another device");
    p.cloud
        .rows
        .borrow_mut()
        .insert("resolved-slot".into(), moved);
    p.run().unwrap();
    assert_eq!(p.tasks().len(), 3);
    let task = p.edit("task:get", json!(id));
    assert_eq!(task["dueDate"], "2026-12-04T11:00:00Z");
    assert_eq!(task["title"], "Moved on another device");
    assert_eq!(task["body"], "Local notes survive a move");
    for neighbor in original.iter().filter(|t| t["id"] != id) {
        assert_eq!(p.edit("task:get", neighbor["id"].clone()), *neighbor);
    }
    assert!(!p.run().unwrap());
    assert_eq!(p.cloud.writes.get(), 0);
}
