use super::*;

fn database() -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    initialize(&mut db).unwrap();
    db
}

fn call(db: &mut Connection, channel: &str, arg: Value) -> Value {
    dispatch(db, channel, &[arg]).unwrap()
}

fn task(db: &mut Connection, title: &str) -> Value {
    call(db, "task:create", json!({"title":title}))
}

#[test]
fn task_order_filters_and_validation() {
    let mut db = database();
    let old = call(
        &mut db,
        "task:create",
        json!({"title":"Projects","tags":[" Client ","CLIENT","Ar,ts"],"today":true}),
    );
    let new = task(&mut db, "Other");
    assert_eq!(call(&mut db, "task:get", new["id"].clone()), new);
    let child = call(
        &mut db,
        "task:create",
        json!({"title":"Project Child","tags":["client"],"parentId":old["id"]}),
    );
    assert_eq!(old["tags"], json!(["client", "arts"]));
    assert_eq!(old["today"], true);
    let list = call(&mut db, "task:list", Value::Null);
    assert_eq!(list[0]["id"], new["id"]);
    assert_eq!(list[2]["id"], child["id"]);
    assert_eq!(
        call(
            &mut db,
            "task:list",
            json!({"parentId":null,"today":true,"tag":"lie","search":"roject","limit":1})
        ),
        json!([old])
    );
    assert_eq!(
        call(&mut db, "task:get-tags", Value::Null),
        json!([{"tag":"client","count":2},{"tag":"arts","count":1}])
    );
    for invalid in [
        json!({"title":"X","status":"unknown"}),
        json!({"title":"","today":true}),
        json!({"title":"X","today":0}),
        json!({"title":"Nested","parentId":child["id"]}),
        json!({"title":"X","reminderOffset":"now"}),
    ] {
        assert!(dispatch(&mut db, "task:create", &[invalid]).is_err());
    }
    assert!(dispatch(
        &mut db,
        "task:update",
        &[json!({"id":old["id"],"parentId":new["id"]})]
    )
    .is_err());
    assert!(dispatch(&mut db, "task:reorder", &[json!([old["id"], "missing"])]).is_err());
    assert_eq!(call(&mut db, "task:list", Value::Null), list);
}

#[test]
fn cli_note_round_trip() {
    let mut db = database();
    // Text resembling editor JSON must remain literal and editable in the GUI.
    let text = "[{\"type\":\"image\"}]\n\nПлан звонка";
    let note = call(&mut db, "notes:create", json!(text));
    let blocks: Value = serde_json::from_str(note["content"].as_str().unwrap()).unwrap();
    assert_eq!(blocks[0]["type"], "paragraph");
    let read = call(&mut db, "notes:read-markdown", note["id"].clone());
    assert_eq!(read["title"], "[{\"type\":\"image\"}]");
    assert_eq!(read["markdown"], text);
    let found = call(&mut db, "search:query", json!({"query":"звонка"}));
    assert_eq!(found["results"][0]["id"], note["id"]);
    assert!(dispatch(&mut db, "notes:create", &[json!(42)]).is_err());
    assert_eq!(
        call(&mut db, "notes:list", Value::Null)["active"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn listing_preserves_empty_draft() {
    let mut db = database();
    let draft = dispatch(&mut db, "notes:create", &[]).unwrap();
    db.execute(
        "UPDATE notes SET created_at='2000' WHERE id=?",
        [draft["id"].as_str().unwrap()],
    )
    .unwrap();
    // An external read must leave the open editor able to save its first text.
    assert_eq!(
        call(&mut db, "notes:list", Value::Null)["active"],
        json!([])
    );
    let saved = dispatch(
        &mut db,
        "notes:save",
        &[draft["id"].clone(), json!("Saved")],
    )
    .unwrap();
    assert_eq!(saved["content"], "Saved");
}

#[test]
fn due_edits_use_profile_offset() {
    let mut db = database();
    put_setting(&db, "notifications.default_offset", "1h").unwrap();
    let dated = call(
        &mut db,
        "task:create",
        json!({"title":"Dated","dueDate":"2040-01-02T10:00"}),
    );
    assert_eq!(dated["reminderOffset"], "1h");
    let explicit = call(
        &mut db,
        "task:create",
        json!({"title":"Explicit","dueDate":"2040-01-02","reminderOffset":null}),
    );
    assert!(explicit["reminderOffset"].is_null());

    let undated = task(&mut db, "Later");
    assert!(dispatch(
        &mut db,
        "task:update",
        &[json!({"id":undated["id"],"reminderTimes":["08:00"]})]
    )
    .is_err());
    let edit = call(
        &mut db,
        "task:update",
        json!({"id":undated["id"],"dueDate":"2040-01-02","reminderTimes":["08:00"]}),
    );
    assert_eq!(edit["reminderOffset"], "1h");
    put_setting(&db, "notifications.default_offset", "1d").unwrap();
    let moved = call(
        &mut db,
        "task:update",
        json!({"id":undated["id"],"dueDate":"2040-01-03"}),
    );
    assert_eq!(moved["reminderOffset"], "1h");
    let cleared = call(
        &mut db,
        "task:update",
        json!({"id":undated["id"],"dueDate":null}),
    );
    assert!(cleared["dueDate"].is_null());
    let explicit = call(
        &mut db,
        "task:update",
        json!({"id":undated["id"],"dueDate":"2040-01-04","reminderOffset":null}),
    );
    assert!(explicit["reminderOffset"].is_null());
}

#[test]
fn mirrored_due_skips_defaults() {
    let mut db = database();
    put_setting(&db, "notifications.default_offset", "1h").unwrap();
    let mirrored = import_apple_task(&db, &json!({"title":"Mirrored"}), None).unwrap();
    let edit = dispatch_apple(
        &mut db,
        "task:update",
        json!({"id":mirrored["id"],"dueDate":"2040-05-01"}),
    )
    .unwrap();
    assert_eq!(edit["reminderOffset"], mirrored["reminderOffset"]);
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert!(call(&mut db, "task:get", mirrored["id"].clone())["dueDate"].is_null());
}

#[test]
fn list_matches_cyrillic() {
    let mut db = database();
    call(
        &mut db,
        "task:create",
        json!({"title":"Проверка CLI","tags":["Здоровье"]}),
    );
    let matches = call(
        &mut db,
        "task:list",
        json!({"search":"проверка cli","tag":"ЗДОРОВЬЕ"}),
    );
    assert_eq!(matches[0]["title"], "Проверка CLI");
}

#[test]
fn bulk_delete_is_atomic() {
    let mut db = database();
    let parent = task(&mut db, "Parent");
    let child = call(
        &mut db,
        "task:create",
        json!({"title":"Active","parentId":parent["id"]}),
    );
    let kept = call(
        &mut db,
        "task:create",
        json!({"title":"Done","status":"done","parentId":parent["id"]}),
    );
    let other = task(&mut db, "Other");
    for invalid in [
        json!({"ids":[other["id"],parent["id"]],"delete":true}),
        json!({"ids":[other["id"],"missing"],"delete":true}),
        json!({"ids":[other["id"],other["id"]],"delete":true}),
        json!({"ids":[other["id"]],"delete":true,"status":"done"}),
    ] {
        assert!(dispatch(&mut db, "task:bulk-change", &[invalid]).is_err());
        assert_eq!(
            call(&mut db, "task:list", Value::Null)
                .as_array()
                .unwrap()
                .len(),
            4
        );
    }

    // The parent and its selected child disappear. The unselected completed child survives.
    call(
        &mut db,
        "task:bulk-change",
        json!({"ids":[parent["id"],other["id"],child["id"]],"delete":true}),
    );
    let remaining = call(&mut db, "task:list", Value::Null);
    assert_eq!(remaining.as_array().unwrap().len(), 1);
    assert_eq!(remaining[0]["id"], kept["id"]);
    assert!(remaining[0]["parentId"].is_null());
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(
        call(&mut db, "task:list", json!({"parentId":parent["id"]}))
            .as_array()
            .unwrap()
            .len(),
        2
    );
    call(&mut db, "task:redo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:list", Value::Null), remaining);
}

#[test]
fn bulk_moves_and_recurrence() {
    let mut db = database();
    let parent = task(&mut db, "Parent");
    let child = call(
        &mut db,
        "task:create",
        json!({"title":"Review","recurrence":"daily","dueDate":"2040-03-20","parentId":parent["id"]}),
    );
    let selected = json!([parent["id"], child["id"]]);
    call(
        &mut db,
        "task:bulk-change",
        json!({"ids":[parent["id"]],"status":"cancelled"}),
    );
    assert_eq!(
        call(&mut db, "task:get", child["id"].clone())["status"],
        "inbox"
    );
    assert!(dispatch(
        &mut db,
        "task:bulk-change",
        &[json!({"ids":[parent["id"]],"status":"done"})]
    )
    .is_err());
    call(
        &mut db,
        "task:bulk-change",
        json!({"ids":selected,"status":"done"}),
    );
    let done = call(&mut db, "task:list", json!({"status":"done"}));
    assert_eq!(done.as_array().unwrap().len(), 2);
    assert!(done
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["cancelledAt"].is_null() && t["completedAt"].is_string()));
    assert_eq!(
        call(&mut db, "task:list", json!({"status":"inbox"}))[0]["dueDate"],
        "2040-03-21"
    );
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(
        call(&mut db, "task:list", Value::Null)
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        call(&mut db, "task:get", parent["id"].clone())["status"],
        "cancelled"
    );
    call(&mut db, "task:redo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:list", json!({"status":"done"})), done);
    let moved = call(
        &mut db,
        "task:bulk-change",
        json!({"ids":selected,"status":"waiting"}),
    );
    assert_eq!(moved["changed"], 2);
    assert!(call(&mut db, "task:list", json!({"status":"waiting"}))
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["completedAt"].is_null()));
    let repeated = call(
        &mut db,
        "task:bulk-change",
        json!({"ids":selected,"status":"waiting"}),
    );
    assert_eq!(repeated["changed"], 0);
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:list", json!({"status":"done"})), done);
}

#[test]
fn cascade_undo_redo_survives_restart_and_twenty_actions() {
    let mut db = database();
    let parent = task(&mut db, "Parent");
    for i in 0..22 {
        call(
            &mut db,
            "task:create",
            json!({"title":format!("Child {i}"),"parentId":parent["id"]}),
        );
    }
    assert!(dispatch(&mut db, "task:complete", &[parent["id"].clone()]).is_err());
    assert!(dispatch(&mut db, "task:delete", &[parent["id"].clone()]).is_err());
    call(
        &mut db,
        "task:complete",
        json!({"id":parent["id"],"completeChildren":true}),
    );
    assert_eq!(
        call(&mut db, "task:list", json!({"status":"done"}))
            .as_array()
            .unwrap()
            .len(),
        23
    );
    initialize(&mut db).unwrap();
    let undo = call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(undo["originalAction"], "complete");
    assert_eq!(
        call(&mut db, "task:list", json!({"status":"inbox"}))
            .as_array()
            .unwrap()
            .len(),
        23
    );
    let redo = call(&mut db, "task:redo-last-user-action", Value::Null);
    assert_eq!(redo["originalEventId"], undo["originalEventId"]);
    assert_eq!(
        call(&mut db, "task:list", json!({"status":"done"}))
            .as_array()
            .unwrap()
            .len(),
        23
    );
    call(
        &mut db,
        "task:delete",
        json!({"id":parent["id"],"cascade":true}),
    );
    assert_eq!(call(&mut db, "task:list", Value::Null), json!([]));
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(
        call(&mut db, "task:list", json!({"parentId":parent["id"]}))
            .as_array()
            .unwrap()
            .len(),
        22
    );
    call(&mut db, "task:redo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:list", Value::Null), json!([]));
}

#[test]
fn reparent_and_reopen_use_status_config() {
    let mut db = database();
    let p = task(&mut db, "Parent");
    let c = call(
        &mut db,
        "task:create",
        json!({"title":"Child","parentId":p["id"]}),
    );
    call(&mut db, "task:cancel", c["id"].clone());
    call(&mut db, "task:delete", p["id"].clone());
    assert!(call(&mut db, "task:list", Value::Null)[0]["parentId"].is_null());
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(
        call(&mut db, "task:list", json!({"parentId":p["id"]}))[0]["id"],
        c["id"]
    );
    call(
        &mut db,
        "task:set-statuses",
        json!({"enabled":["inbox","review","active","done"],"order":["review","active","done"]}),
    );
    let opened = call(&mut db, "task:reopen", c["id"].clone());
    assert_eq!(opened["status"], "review");
    assert!(opened["cancelledAt"].is_null());
    assert_eq!(
        call(&mut db, "task:redo-last-user-action", Value::Null)["undone"],
        false
    );
}

#[test]
fn series_child_keeps_parent() {
    let mut db = database();
    let parent = task(&mut db, "Project");
    let child = call(
        &mut db,
        "task:create",
        json!({
            "title":"Weekly check","parentId":parent["id"],"plannedDate":"2040-01-03","recurrence":"weekly"
        }),
    );
    call(&mut db, "task:complete", child["id"].clone());
    let series = call(&mut db, "task:series", json!({"id":child["id"]}));
    assert_eq!(series["items"][1]["parentId"], parent["id"]);
    call(&mut db, "task:skip", json!({"id":series["items"][1]["id"]}));
    let series = call(&mut db, "task:series", json!({"id":child["id"]}));
    assert_eq!(series["items"][2]["parentId"], parent["id"]);
}

#[test]
fn series_migration_orphans() {
    let mut db = database();
    let parent = task(&mut db, "Original project");
    let other = task(&mut db, "Other project");
    let mut pairs = Vec::new();
    for title in ["Untouched", "Detached", "Missing evidence"] {
        let start = call(
            &mut db,
            "task:create",
            json!({
                "title":title,"parentId":parent["id"],"recurrence":"weekly","dueDate":"2040-05-01"
            }),
        );
        call(&mut db, "task:complete", start["id"].clone());
        let next =
            call(&mut db, "task:series", json!({"id":start["id"]}))["items"][1]["id"].clone();
        // Recreate the old generator's missing parent in both the record and creation log.
        db.execute(
            "UPDATE tasks SET parent_id=NULL WHERE id=?",
            [next.as_str().unwrap()],
        )
        .unwrap();
        db.execute("UPDATE task_events SET after=json_set(json_remove(after,'$.recurrenceZone'),'$.parentId',NULL)
            WHERE task_id=? AND action='create'", [next.as_str().unwrap()]).unwrap();
        pairs.push((start["id"].clone(), next));
    }
    call(
        &mut db,
        "task:update",
        json!({"id":pairs[1].1,"parentId":other["id"]}),
    );
    call(
        &mut db,
        "task:update",
        json!({"id":pairs[1].1,"parentId":null}),
    );
    db.execute(
        "DELETE FROM task_events WHERE task_id=? AND action='complete'",
        [pairs[2].0.as_str().unwrap()],
    )
    .unwrap();
    db.execute_batch("ALTER TABLE tasks DROP COLUMN recurrence_zone")
        .unwrap();
    db.execute_batch(include_str!("migrations/0024_series_zone.sql"))
        .unwrap();
    assert_eq!(
        call(&mut db, "task:get", pairs[0].1.clone())["parentId"],
        parent["id"]
    );
    for (_, id) in &pairs[1..] {
        assert!(call(&mut db, "task:get", id.clone())["parentId"].is_null());
    }
    // A migration repair alone must not block reopening the previous occurrence.
    call(&mut db, "task:reopen", pairs[0].0.clone());
}

#[test]
fn series_zone_dst_and_edits() {
    let mut db = database();
    let first = call(
        &mut db,
        "task:create",
        json!({
            "title":"Berlin","dueDate":"2040-03-23T09:00+01:00","plannedDate":"2040-03-22T08:30",
            "recurrence":"weekly","recurrenceZone":"Europe/Berlin"
        }),
    );
    assert_eq!(first["plannedDate"], "2040-03-22T08:30:00+01:00");
    let series = call(&mut db, "task:series", json!({"id":first["id"]}));
    assert_eq!(series["next"]["dueDate"], "2040-03-30T09:00:00+02:00");
    call(&mut db, "task:complete", first["id"].clone());
    let series = call(&mut db, "task:series", json!({"id":first["id"]}));
    assert_eq!(
        series["items"][1]["plannedDate"],
        "2040-03-29T08:30:00+02:00"
    );
    assert_eq!(series["items"][1]["recurrenceZone"], "Europe/Berlin");
    assert!(dispatch(
        &mut db,
        "task:update",
        &[json!({"id":first["id"],"recurrenceZone":"Mars/Base"})]
    )
    .is_err());
    let next = &series["items"][1];
    let updated = call(
        &mut db,
        "task:update",
        json!({"id":next["id"],"recurrenceZone":"Asia/Tokyo"}),
    );
    assert_eq!(updated["dueDate"], "2040-03-30T16:00:00+09:00");
    let cleared = call(
        &mut db,
        "task:update",
        json!({"id":next["id"],"recurrence":null}),
    );
    assert!(cleared["recurrenceZone"].is_null());
}

#[test]
fn series_zone_nominal_gap() {
    let mut db = database();
    let first = call(
        &mut db,
        "task:create",
        json!({
            "title":"Night","plannedDate":"2040-03-24T02:30","recurrence":"weekly","recurrenceZone":"Europe/Berlin"
        }),
    );
    // Start the day before spring forward, then change to a daily series.
    call(
        &mut db,
        "task:update",
        json!({"id":first["id"],"recurrence":"daily"}),
    );
    call(&mut db, "task:skip", json!({"id":first["id"]}));
    let series = call(&mut db, "task:series", json!({"id":first["id"]}));
    assert_eq!(
        series["items"][1]["plannedDate"],
        "2040-03-25T03:30:00+02:00"
    );
    assert_eq!(series["next"]["plannedDate"], "2040-03-26T02:30:00+02:00");
}

#[test]
fn series_zone_fold() {
    let mut db = database();
    let before = call(
        &mut db,
        "task:create",
        json!({"title":"Night","recurrence":"daily",
        "dueDate":"2040-10-27T02:30","recurrenceZone":"Europe/Berlin"}),
    );
    assert_eq!(
        call(&mut db, "task:series", json!({"id":before["id"]}))["next"]["dueDate"],
        "2040-10-28T02:30:00+02:00"
    );
    // Selecting a repeated hour manually requires an explicit offset.
    let patch = |due: &str| json!({"id":before["id"],"dueDate":due});
    assert!(dispatch(&mut db, "task:update", &[patch("2040-10-28T02:30")]).is_err());
    assert_eq!(
        call(&mut db, "task:update", patch("2040-10-28T02:30+01:00"))["dueDate"],
        "2040-10-28T02:30:00+01:00"
    );
}

#[test]
fn recurrence_uses_calendar_time_and_preserves_task_fields() {
    assert_eq!(
        recurrence::next("monthly", "2026-01-31").as_deref(),
        Some("2026-03-31")
    );
    assert_eq!(
        recurrence::next("every weekday", "2026-02-20T14:30").as_deref(),
        Some("2026-02-23T14:30")
    );
    assert_eq!(
        recurrence::next("every mon", "2026-02-23").as_deref(),
        Some("2026-03-02")
    );
    assert_eq!(
        recurrence::next("every 2 weeks", "2026-02-23").as_deref(),
        Some("2026-03-09")
    );
    assert!(recurrence::next("whenever", "2026-01-01").is_none());
    let mut db = database();
    let first = call(
        &mut db,
        "task:create",
        json!({"title":"Review","recurrence":"every weekday","dueDate":"2040-02-17T14:30","tags":["work"],"reminderOffset":"1h","today":true}),
    );
    call(&mut db, "task:complete", first["id"].clone());
    let list = call(&mut db, "task:list", json!({"status":"inbox"}));
    assert_eq!(list[0]["recurrenceSourceId"], first["id"]);
    assert_eq!(list[0]["dueDate"], "2040-02-20T14:30");
    assert_eq!(list[0]["today"], false);
    assert_eq!(list[0]["tags"], json!(["work"]));
}

#[test]
fn fts_tracks_notes_tasks_tags_soft_delete_and_restore() {
    let mut db = database();
    let task = call(
        &mut db,
        "task:create",
        json!({"title":"Отчёт","tags":["проект"]}),
    );
    let note = call(&mut db, "notes:create", Value::Null);
    dispatch(
        &mut db,
        "notes:save",
        &[note["id"].clone(), json!("Отчёт по проекту")],
    )
    .unwrap();
    let search = |db: &mut Connection| call(db, "search:query", json!({"query":"проек","limit":1}));
    let page = search(&mut db);
    assert_eq!(page["types"], json!(["task", "note"]));
    assert_eq!(page["total"], 2);
    assert_eq!(page["results"].as_array().unwrap().len(), 1);
    call(&mut db, "notes:archive", note["id"].clone());
    call(&mut db, "task:delete", task["id"].clone());
    assert_eq!(search(&mut db)["total"], 0);
    let version = |db: &Connection| {
        db.pragma_query_value(None, "schema_version", |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let before = version(&db);
    initialize(&mut db).unwrap();
    assert_eq!(
        before,
        version(&db),
        "Opening a migrated profile must reuse its search indexes"
    );
    call(&mut db, "task:undo-last-user-action", Value::Null);
    call(&mut db, "notes:restore", note["id"].clone());
    assert_eq!(search(&mut db)["total"], 2);
    call(
        &mut db,
        "task:update",
        json!({"id":task["id"],"tags":["updated"]}),
    );
    assert_eq!(search(&mut db)["types"], json!(["note"]));
    assert_eq!(
        call(&mut db, "notes:permanent-delete", note["id"].clone()),
        true
    );
    assert_eq!(search(&mut db)["total"], 0);
    assert_eq!(
        call(&mut db, "search:query", json!({"query":"  "}))["results"],
        json!([])
    );
}

#[test]
fn search_chat_scope_and_limit() {
    let mut db = database();
    db.execute(
        "INSERT INTO conversations(id,title) VALUES ('thread','Calendar')",
        [],
    )
    .unwrap();
    for role in ["user", "assistant", "tool"] {
        db.execute("INSERT INTO chat_messages(id,role,content,conversation_id) VALUES (?1,?1,'needle','thread')",[role]).unwrap();
    }
    call(&mut db, "task:create", json!({"title":"needle"}));
    assert_eq!(
        call(&mut db, "search:query", json!({"query":"needle"}))["total"],
        1
    );
    let response = call(
        &mut db,
        "search:query",
        json!({"query":"needle","includeChats":true,"limit":2}),
    );
    assert_eq!(response["total"], 3);
    assert_eq!(response["results"].as_array().unwrap().len(), 2);
    let hit = response["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["type"] == "chat")
        .unwrap();
    assert_eq!(hit["conversationId"], "thread");
    assert_eq!(hit["conversationTitle"], "Calendar");
}

#[test]
fn notes_cleanup_duplicate_and_markdown() {
    let mut db = database();
    let n = call(&mut db, "notes:create", Value::Null);
    let content=json!([{"type":"heading","content":[{"type":"text","text":"Heading"}],"props":{"level":2},"children":[{"type":"checkListItem","props":{"checked":true},"content":"Completed"}]}]).to_string();
    dispatch(&mut db, "notes:save", &[n["id"].clone(), json!(content)]).unwrap();
    let pinned = call(&mut db, "notes:pin", n["id"].clone());
    assert_eq!(pinned["isPinned"], true);
    let clone = call(&mut db, "notes:duplicate", n["id"].clone());
    assert_eq!(clone["content"], pinned["content"]);
    assert_eq!(clone["isPinned"], false);
    assert_ne!(clone["id"], n["id"]);
    assert_eq!(
        call(&mut db, "notes:list", Value::Null)["active"][0]["id"],
        pinned["id"]
    );
    let meta = dispatch_ai(&mut db, "notes:read-markdown", &[n["id"].clone()]).unwrap();
    assert_eq!(meta["title"], "Heading");
    assert_eq!(meta["markdown"], "## Heading\n- [x] Completed");
    db.execute("INSERT INTO notes(id,title,content,created_at,status) VALUES ('ghost','','','2000','active')",[]).unwrap();
    assert_eq!(
        call(&mut db, "notes:list", Value::Null)["active"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn onboarding_memory_events_and_hidden_credentials() {
    let mut db = database();
    assert_eq!(
        call(&mut db, "settings:get-bootstrap-state", Value::Null)["status"],
        "onboarding"
    );
    call(&mut db, "settings:mark-bootstrap-completed", Value::Null);
    assert_eq!(
        call(&mut db, "settings:get-bootstrap-completed", Value::Null)["completed"],
        true
    );
    let a = call(
        &mut db,
        "settings:update-memory-state",
        json!({"identity":"Custom","memory":"old"}),
    );
    let before = call(
        &mut db,
        "settings:get-memory-history",
        json!({"layer":"identity"}),
    );
    call(
        &mut db,
        "settings:update-memory-state",
        json!({"identity":"Custom","memory":"new"}),
    );
    assert_eq!(
        before,
        call(
            &mut db,
            "settings:get-memory-history",
            json!({"layer":"identity"})
        )
    );
    let event = call(
        &mut db,
        "settings:get-memory-history",
        json!({"layer":"memory","limit":1}),
    )["events"][0]["id"]
        .clone();
    assert_eq!(
        call(
            &mut db,
            "settings:undo-memory-event",
            json!({"eventId":event})
        )["state"],
        a
    );
    for key in [
        "api_key_openai",
        "encrypted_ai_custom_key",
        "ai_openrouter_key",
    ] {
        put_setting(&db, key, "SECRET").unwrap();
        assert_eq!(call(&mut db, "settings:get", json!(key)), Value::Null);
        assert!(dispatch(&mut db, "settings:set", &[json!(key), json!("value")]).is_err());
    }
    assert!(!call(&mut db, "settings:get-all", Value::Null)
        .to_string()
        .contains("SECRET"));
}

#[test]
fn ai_and_user_histories_are_separate_and_last_snapshot_is_audited() {
    let mut db = database();
    let manual = task(&mut db, "Manual");
    let ai = dispatch_ai(&mut db, "task:create", &[json!({"title":"Assistant"})]).unwrap();
    let undo = call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(undo["targetTaskId"], manual["id"]);
    assert_eq!(call(&mut db, "task:list", Value::Null), json!([ai]));
    let undo = undo_ai(&mut db, None).unwrap();
    assert_eq!(undo["targetTaskId"], ai["id"]);
    assert!(undo["undoEventId"].is_string());
    assert_eq!(call(&mut db, "task:list", Value::Null), json!([]));
}

#[test]
fn context_honors_zone_counts_sections_and_explicit_memory() {
    let mut db = database();
    call(
        &mut db,
        "settings:update-memory-state",
        json!({"memory":"Always use Rust."}),
    );
    let member = call(
        &mut db,
        "task:create",
        json!({"title":"Today Task","today":true,"tags":["work"],"dueDate":"2026-01-01"}),
    );
    let context = call(
        &mut db,
        "settings:get-identity-context-snapshot",
        json!({"liveContext":{"now":"2026-03-01T04:05:00Z","timezone":"America/New_York"}}),
    );
    let prompt = context["compiledPrompt"].as_str().unwrap();
    assert!(
        prompt.contains("Saturday, February 28, 2026 at 11:05 PM (America/New_York)"),
        "{prompt}"
    );
    assert!(prompt.contains("Always use Rust."));
    assert!(prompt.contains(&format!(
        "[{}] Today Task (due:2026-01-01, OVERDUE, tags:work)",
        member["id"].as_str().unwrap()
    )));
    assert!(prompt.contains("Active: 1 | Inbox: 1 | Overdue: 1 | Due soon: 0"));
    assert_eq!(context["notes"], Value::Null);
    assert_eq!(context["sections"][4]["included"], false);
    assert_eq!(context["estimatedTotalTokens"], context["tokenBudget"]);
}

#[test]
fn overdue_uses_local_calendar_day() {
    let mut db = database();
    let snapshot = |db: &mut Connection, now: &str| {
        let context = call(
            db,
            "settings:get-identity-context-snapshot",
            json!({"liveContext":{"now":now,"timezone":"America/New_York","tasks":[
                {"id":"1","title":"All day","status":"active","today":true,"dueDate":"2026-03-08"},
                {"id":"2","title":"Timed","status":"active","today":true,"dueDate":"2026-03-08T23:59:58-04:00"}
            ]}}),
        );
        context["compiledPrompt"].as_str().unwrap().to_owned()
    };
    assert!(snapshot(&mut db, "2026-03-09T03:59:59Z").contains("Overdue: 1"));
    assert!(snapshot(&mut db, "2026-03-09T04:00:00Z").contains("Overdue: 2"));
}

#[test]
fn journal_retention_and_lookup_cover_archived_rows() {
    let mut db = database();
    db.execute("INSERT INTO ai_journal(id,content,category,created_at) VALUES ('old','Early progress','progress','2000-01-01')",[]).unwrap();
    dispatch_ai(
        &mut db,
        "journal:write",
        &[json!({"category":"progress","content":"New progress"})],
    )
    .unwrap();
    let entries = call(
        &mut db,
        "settings:read-journal",
        json!({"category":"progress"}),
    );
    assert_eq!(entries["entries"].as_array().unwrap().len(), 1);
    let old = dispatch_ai(
        &mut db,
        "journal:search",
        &[json!({"query":"progress","fromDate":"1999","toDate":"2001"})],
    )
    .unwrap();
    assert_eq!(old[0]["id"], "old");
    assert!(dispatch(&mut db, "journal:write", &[json!({"content":"outside AI"})]).is_err());
}

#[test]
fn migrates_legacy_database_and_preserves_original_progress() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE __drizzle_migrations(id serial primary key,hash text not null,created_at numeric);").unwrap();
    let (stamp, hash, sql) = migrations::MIGRATIONS[0];
    db.execute_batch(sql).unwrap();
    db.execute(
        "INSERT INTO __drizzle_migrations(hash,created_at) VALUES (?,?)",
        params![hash, stamp],
    )
    .unwrap();
    db.execute("INSERT INTO tasks(id,parent_id,title,client,body) VALUES ('old','missing','Original','ACME',?)",[json!([{"type":"image","props":{"url":"untask-file://legacy.png"}}]).to_string()]).unwrap();
    db.execute(
        "INSERT INTO scratchpad(id,content) VALUES ('legacy','Saved')",
        [],
    )
    .unwrap();
    initialize(&mut db).unwrap();
    initialize(&mut db).unwrap();
    let old = call(&mut db, "task:list", Value::Null);
    assert_eq!(old[0]["parentId"], Value::Null);
    assert_eq!(old[0]["body"], Value::Null);
    assert_eq!(old[0]["tags"], json!(["acme"]));
    assert_eq!(
        call(&mut db, "notes:get", json!("legacy"))["content"],
        "# Migrated notes\n\nSaved"
    );
    let attachments = rows(&db, "SELECT * FROM attachments", []).unwrap();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0]["storedName"], "legacy.png");
    assert_eq!(
        db.query_row("SELECT count(*) FROM __drizzle_migrations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        migrations::MIGRATIONS.len() as i64
    );
}

#[test]
fn startup_cleanup_only_affects_old_terminal_entities() {
    let mut db = database();
    db.execute_batch("INSERT INTO tasks(id,title,status,completed_at,today) VALUES ('y','Done','done','2010',1),('a','Keep','active','2010',1);
        INSERT INTO notes(id,title,content,status,updated_at) VALUES ('n','','Old','archived','2010');").unwrap();
    put_setting(&db, "tasks.auto_clean_days", "30").unwrap();
    initialize(&mut db).unwrap();
    let list = call(&mut db, "task:list", Value::Null);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], "a");
    assert_eq!(list[0]["today"], true);
    assert!(call(&mut db, "notes:get", json!("n")).is_null());
}

#[test]
fn series_completion_and_reopen_are_atomic() {
    let mut db = database();
    let t = call(
        &mut db,
        "task:create",
        json!({"title":"Sample", "dueDate":"2040-01-31", "recurrence":"monthly"}),
    );
    let id = t["id"].clone();
    call(&mut db, "task:complete", id.clone());
    call(&mut db, "task:complete", id.clone());
    let open = call(&mut db, "task:list", json!({"status":"inbox"}));
    assert_eq!(open.as_array().unwrap().len(), 1);
    assert_eq!(open[0]["dueDate"], "2040-03-31");
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:list", Value::Null), json!([t]));
    call(&mut db, "task:redo-last-user-action", Value::Null);
    call(&mut db, "task:reopen", id.clone());
    assert_eq!(
        call(&mut db, "task:list", Value::Null)
            .as_array()
            .unwrap()
            .len(),
        1
    );
    call(&mut db, "task:complete", id.clone());
    let successor = call(&mut db, "task:list", json!({"status":"inbox"}))[0]["id"].clone();
    call(
        &mut db,
        "task:update",
        json!({"id":successor,"title":"Edited"}),
    );
    assert!(dispatch(&mut db, "task:reopen", &[id]).is_err());
    assert_eq!(call(&mut db, "task:get", successor)["title"], "Edited");
}

#[test]
fn task_views_paginate_after_local_date_filters() {
    let mut db = database();
    let now = chrono::Local::now();
    let today = now.date_naive();
    let next = today.succ_opt().unwrap();
    let later = next.succ_opt().unwrap();
    let old = today.pred_opt().unwrap();
    let tasks = [
        json!({"title":"manual","today":true}),
        json!({"title":"both","dueDate":today.to_string(),"plannedDate":next.to_string(),"priority":"low"}),
        json!({"title":"planned","plannedDate":today.to_string(),"dueDate":later.to_string(),"priority":"high"}),
        json!({"title":"overdue","dueDate":old.to_string()}),
        json!({"title":"plan only","plannedDate":next.to_string()}),
        json!({"title":"old plan","plannedDate":old.to_string()}),
        json!({"title":"done","plannedDate":today.to_string(),"status":"done"}),
    ];
    for t in tasks {
        call(&mut db, "task:create", t);
    }
    let titles = |db: &mut Connection, arg| -> Vec<String> {
        call(db, "task:list", arg)
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["title"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(titles(&mut db, json!({"unscheduled":true})), ["manual"]);
    let active_today = titles(&mut db, json!({"view":"today","sort":"priority"}));
    assert_eq!(active_today, ["planned", "both", "manual"]);
    assert_eq!(
        active_today,
        titles(&mut db, json!({"today":true,"sort":"priority"}))
    );
    assert_eq!(titles(&mut db, json!({"view":"overdue"})), ["overdue"]);
    let upcoming = titles(&mut db, json!({"view":"upcoming"}));
    assert_eq!(upcoming.len(), 3);
    assert_eq!(upcoming[2], "planned");
    assert_eq!(
        titles(&mut db, json!({"view":"upcoming","limit":1,"offset":1})),
        upcoming[1..2]
    );
    assert_eq!(
        titles(
            &mut db,
            json!({"dueFrom":today.to_string(),"dueTo":later.to_string(),"sort":"due"})
        ),
        ["both", "planned"]
    );
    let week = json!({"planFrom":next.to_string(),"planTo":later.to_string(),"sort":"priority"});
    assert_eq!(titles(&mut db, week.clone()), ["both", "plan only"]);
    let mut page = week;
    page["limit"] = json!(1);
    page["offset"] = json!(1);
    assert_eq!(titles(&mut db, page), ["plan only"]);
    assert_eq!(
        titles(
            &mut db,
            json!({"planTo":today.to_string(),"dueFrom":later.to_string()})
        ),
        ["planned"]
    );
    assert!(dispatch(
        &mut db,
        "task:list",
        &[json!({"planFrom":later.to_string(),"planTo":next.to_string()})]
    )
    .is_err());
    let instant = today
        .and_hms_opt(9, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .earliest()
        .unwrap();
    let outside = instant
        .with_timezone(&chrono::FixedOffset::west_opt(12 * 3600).unwrap())
        .to_rfc3339();
    call(
        &mut db,
        "task:create",
        json!({"title":"remote","plannedDate":outside,"dueDate":outside}),
    );
    assert!(titles(
        &mut db,
        json!({"view":"today","dueFrom":today.to_string(),"dueTo":today.to_string()})
    )
    .contains(&"remote".into()));
    assert!(dispatch(&mut db, "task:list", &[json!({"offset":-1})]).is_err());
    assert!(dispatch(&mut db, "task:list", &[json!({"dueFrom":"2050-02-31"})]).is_err());
}

#[test]
fn recurrence_skips_lost_slots_and_ai_undo_restores_the_series() {
    let clock = recurrence::wall("2026-12-02T12:00").unwrap();
    assert_eq!(
        recurrence::after("daily", "2026-11-25", clock).as_deref(),
        Some("2026-12-03")
    );
    assert_eq!(
        recurrence::next("yearly", "2024-02-29").as_deref(),
        Some("2028-02-29")
    );
    assert!(recurrence::next("every 0 days", "2026-11-25").is_none());
    let mut db = database();
    let task = call(
        &mut db,
        "task:create",
        json!({"title":"AI series","dueDate":"2040-01-31","plannedDate":"2040-01-28T10:00","recurrence":"monthly",
        "reminderRules":[{"kind":"before","minutes":60},{"kind":"absolute","at":"2040-01-10T09:00:00Z"}]}),
    );
    let id = task["id"].as_str().unwrap();
    dispatch_ai(&mut db, "task:complete", &[json!(id)]).unwrap();
    let generated = call(&mut db, "task:list", json!({"status":"inbox"}));
    assert_eq!(generated[0]["plannedDate"], "2040-03-28T10:00");
    assert_eq!(
        generated[0]["reminderRules"],
        json!([{"kind":"before","minutes":60}])
    );
    let event: String = db
        .query_row(
            "SELECT id FROM task_events WHERE task_id=? AND action='complete'",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    undo_ai_from_ui(&mut db, Some(&event)).unwrap();
    assert_eq!(call(&mut db, "task:list", Value::Null), json!([task]));
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(
        call(&mut db, "task:list", json!({"status":"inbox"})),
        generated
    );
}

#[test]
fn redo_creation_preserves_attachments() {
    let mut db = database();
    let task = task(&mut db, "Attachment owner");
    let id = task["id"].as_str().unwrap();
    db.execute("INSERT INTO attachments(id,task_id,stored_name,original_name,size) VALUES('sample',?,'saved.txt','note.txt',4)",[id]).unwrap();
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert!(dispatch(&mut db, "task:get", &[json!(id)]).is_err());
    call(&mut db, "task:redo-last-user-action", Value::Null);
    let restored: i64 = db
        .query_row(
            "SELECT count(*) FROM attachments WHERE task_id=? AND id='sample'",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(restored, 1);
}

#[test]
fn skip_series_is_one_undo_action() {
    let mut db = database();
    let task = call(
        &mut db,
        "task:create",
        json!({"title":"Plan", "plannedDate":"2040-01-03T11:00", "recurrence":"weekly"}),
    );
    let arg = json!({"id":task["id"]});
    let skipped = call(&mut db, "task:skip", arg.clone());
    assert_eq!(skipped["status"], "cancelled");
    assert!(skipped["skippedAt"].is_string());
    assert!(skipped["completedAt"].is_null());
    assert_eq!(call(&mut db, "task:skip", arg.clone()), skipped);
    assert!(dispatch(&mut db, "task:complete", &[task["id"].clone()]).is_err());
    let history = call(&mut db, "task:series", arg.clone());
    assert_eq!(
        history["next"],
        json!({"plannedDate":"2040-01-17T11:00","dueDate":null})
    );
    let series = &history["items"];
    assert_eq!(series.as_array().unwrap().len(), 2);
    assert_eq!(series[1]["plannedDate"], "2040-01-10T11:00");
    assert!(series[1]["dueDate"].is_null());
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(
        call(&mut db, "task:series", arg.clone())["items"],
        json!([task])
    );
    call(&mut db, "task:redo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:series", arg), history);
}

#[test]
fn standalone_keeps_successor() {
    let mut db = database();
    let original = call(
        &mut db,
        "task:create",
        json!({"title":"Monthly", "dueDate":"2040-03-01", "recurrence":"monthly"}),
    );
    let id = original["id"].clone();
    call(&mut db, "task:complete", id.clone());
    let next = call(&mut db, "task:list", json!({"status":"inbox"}))[0]["id"].clone();
    let edited = call(
        &mut db,
        "task:update",
        json!({"id":next,"title":"Edited next"}),
    );
    assert!(dispatch(&mut db, "task:reopen", std::slice::from_ref(&id)).is_err());
    let arg = json!({"id":id, "standalone":true});
    let opened = call(&mut db, "task:reopen", arg.clone());
    assert!(opened["recurrence"].is_null());
    assert_eq!(call(&mut db, "task:reopen", arg), opened);
    assert_eq!(
        call(&mut db, "task:series", json!({"id":next}))["items"],
        json!([edited])
    );
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:get", id.clone())["status"], "done");
    assert_eq!(call(&mut db, "task:get", next.clone()), edited);
    call(&mut db, "task:redo-last-user-action", Value::Null);
    call(
        &mut db,
        "task:update",
        json!({"id":id,"recurrence":"weekly"}),
    );
    call(&mut db, "task:complete", id.clone());
    assert_eq!(
        call(&mut db, "task:series", json!({"id":id}))["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        call(&mut db, "task:series", json!({"id":next}))["items"],
        json!([edited])
    );
}

#[test]
fn older_snapshot_can_reopen() {
    let mut db = database();
    let task = call(
        &mut db,
        "task:create",
        json!({"title":"Carry over","plannedDate":"2040-04-04","recurrence":"daily"}),
    );
    call(&mut db, "task:complete", task["id"].clone());
    // Simulate the format saved by the preceding Takt release.
    db.execute(
        "UPDATE task_events SET after=json_remove(after,'$.skippedAt') WHERE action='create'",
        [],
    )
    .unwrap();
    let restored = call(&mut db, "task:reopen", task["id"].clone());
    assert_eq!(restored["plannedDate"], task["plannedDate"]);
    assert_eq!(
        call(&mut db, "task:series", json!({"id":task["id"]}))["items"],
        json!([restored])
    );
}

#[test]
fn trash_restore_is_selective_and_undoable() {
    let mut db = database();
    let parent = task(&mut db, "Project")["id"].clone();
    let child = call(
        &mut db,
        "task:create",
        json!({"title":"Child","parentId":parent,"reminderIntervalMinutes":60}),
    )["id"]
        .clone();
    call(&mut db, "task:delete", json!({"id":parent,"cascade":true}));
    let later = task(&mut db, "Unrelated")["id"].clone();
    assert_eq!(
        call(&mut db, "task:trash", Value::Null)
            .as_array()
            .unwrap()
            .len(),
        2
    );
    call(&mut db, "task:restore", json!({"ids":[child]}));
    assert!(call(&mut db, "task:get", child.clone())["parentId"].is_null());
    assert_eq!(call(&mut db, "task:trash", Value::Null)[0]["id"], parent);
    call(&mut db, "task:undo-last-user-action", Value::Null);
    call(&mut db, "task:redo-last-user-action", Value::Null);
    assert!(call(&mut db, "task:get", child.clone())["parentId"].is_null());
    call(&mut db, "task:undo-last-user-action", Value::Null);
    let selected = json!({"ids":[child,parent]});
    assert_eq!(call(&mut db, "task:restore", selected)["changed"], 2);
    assert_eq!(call(&mut db, "task:get", child.clone())["parentId"], parent);
    assert_eq!(call(&mut db, "task:trash", Value::Null), json!([]));
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(
        call(&mut db, "task:trash", Value::Null)
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(call(&mut db, "task:get", later.clone())["id"], later);
    call(&mut db, "task:redo-last-user-action", Value::Null);
    assert_eq!(
        call(&mut db, "task:get", child)["reminderIntervalMinutes"],
        60
    );
    task(&mut db, "Undo my creation");
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:trash", Value::Null), json!([]));
}

#[test]
fn cli_guarded_group_and_note_block() {
    let mut db = database();
    let dir = tempfile::tempdir().unwrap();
    let mut cli =
        |channel: &str, args: Vec<Value>| dispatch_cli(&mut db, dir.path(), channel, &args, None);
    let a = cli("task:create", vec![json!({"title":"A"})]).unwrap();
    let b = cli("task:create", vec![json!({"title":"B"})]).unwrap();
    let b_id = b["id"].as_str().unwrap();
    let guards = json!({(a["id"].as_str().unwrap()):a["revision"],(b_id):b["revision"]});
    cli("task:update", vec![json!({"id":b_id,"title":"Changed"})]).unwrap();
    for op in [json!({"status":"done"}), json!({"delete":true})] {
        let mut group = json!({"ids":[a["id"],b_id],"ifRevisions":guards});
        group
            .as_object_mut()
            .unwrap()
            .extend(op.as_object().unwrap().clone());
        assert!(cli("task:bulk-change", vec![group]).is_err());
    }
    assert!(cli(
        "task:complete",
        vec![json!({"id":b_id,"ifRevision":b["revision"]})]
    )
    .is_err());
    assert!(cli(
        "task:delete",
        vec![json!({"id":b_id,"ifRevision":b["revision"]})]
    )
    .is_err());
    assert_eq!(
        cli("task:get", vec![a["id"].clone()]).unwrap()["status"],
        "inbox"
    );

    let note = cli("notes:create", vec![json!("First\nSecond")]).unwrap()["id"].clone();
    let file = cli(
        "cli:attachment-add",
        vec![json!({"filename":"keep.txt","data":"eA==","noteId":note})],
    )
    .unwrap();
    let info = cli("notes:blocks", vec![note.clone()]).unwrap();
    assert_eq!(info["blocks"][1]["path"], "2");
    let edit = json!({"id":note,"path":"2","ifRevision":info["revision"],"text":"Fixed"});
    cli("notes:edit-block", vec![edit.clone()]).unwrap();
    assert!(cli("notes:edit-block", vec![edit]).is_err());
    let read = cli("notes:read-markdown", vec![note.clone()]).unwrap();
    assert!(read["markdown"]
        .as_str()
        .unwrap()
        .starts_with("First\nFixed\n"));
    assert_eq!(
        cli("cli:attachment-list-note", vec![json!({"noteId":note})]).unwrap(),
        json!([file])
    );
}

#[test]
fn trash_cleanup_respects_restoration_and_retention() {
    let mut db = database();
    let t = task(&mut db, "Old completed item")["id"].clone();
    call(&mut db, "task:complete", t.clone());
    db.execute(
        "UPDATE tasks SET completed_at='2001-01-01' WHERE id=?",
        [t.as_str().unwrap()],
    )
    .unwrap();
    put_setting(&db, "tasks.auto_clean_days", "7").unwrap();
    initialize(&mut db).unwrap();
    assert_eq!(call(&mut db, "task:trash", Value::Null)[0]["id"], t);
    call(&mut db, "task:restore", json!({"ids":[t]}));
    initialize(&mut db).unwrap();
    assert_eq!(call(&mut db, "task:get", t.clone())["status"], "done");
    call(&mut db, "task:delete", t.clone());
    db.execute(
        "UPDATE tasks SET deleted_at='2001-01-01' WHERE id=?",
        [t.as_str().unwrap()],
    )
    .unwrap();
    initialize(&mut db).unwrap();
    assert_eq!(call(&mut db, "task:trash", Value::Null), json!([]));
}

#[test]
fn trash_migration_distinguishes_old_deletions() {
    let mut db = database();
    let deleted = task(&mut db, "Actually deleted")["id"].clone();
    call(&mut db, "task:delete", deleted.clone());
    task(&mut db, "Undone create");
    call(&mut db, "task:undo-last-user-action", Value::Null);
    let series = call(
        &mut db,
        "task:create",
        json!({"title":"Series","recurrence":"weekly","dueDate":"2042-06-01"}),
    )["id"]
        .clone();
    call(&mut db, "task:complete", series.clone());
    call(&mut db, "task:reopen", series);
    db.execute_batch("DROP TRIGGER task_leaves_trash; DROP TABLE task_trash; UPDATE task_events SET action='delete' WHERE action='retract'").unwrap();
    db.execute_batch(include_str!("migrations/0026_task_trash.sql"))
        .unwrap();
    let trash = call(&mut db, "task:trash", Value::Null);
    assert_eq!(trash.as_array().unwrap().len(), 1);
    assert_eq!(trash[0]["id"], deleted);
}

#[test]
fn cli_cascade_checks_descendant_revisions() {
    let mut db = database();
    let dir = tempfile::tempdir().unwrap();
    let mut cli = |channel: &str, arg: Value, key: Option<&str>| {
        dispatch_cli(&mut db, dir.path(), channel, &[arg], key)
    };
    let root = cli("task:create", json!({"title":"Area"}), None).unwrap()["id"].clone();
    let child =
        cli("task:create", json!({"title":"Work","parentId":root}), None).unwrap()["id"].clone();
    let inspected = cli("task:get", root.clone(), None).unwrap();
    cli(
        "task:update",
        json!({"id":child,"title":"Edited later"}),
        None,
    )
    .unwrap();
    let changed = cli("task:get", root.clone(), None).unwrap();
    assert_eq!(inspected["revision"], changed["revision"]);
    assert_ne!(inspected["treeRevision"], changed["treeRevision"]);
    assert!(cli(
        "task:delete",
        json!({"id":root,"cascade":true,"ifRevision":inspected["treeRevision"]}),
        None
    )
    .is_err());
    let deletion = json!({"id":root,"cascade":true,"ifRevision":changed["treeRevision"]});
    cli("task:delete", deletion.clone(), Some("confirmed")).unwrap();
    assert!(cli("task:delete", deletion, Some("confirmed")).is_ok());
    assert_eq!(
        cli("task:trash", Value::Null, None)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn cli_edit_nested_paragraph_preserves_other_blocks_and_styles() {
    let mut db = database();
    let note = call(&mut db, "notes:create", json!("Legacy"))["id"].clone();
    let file = json!({"type":"file","props":{"name":"keep","url":"untask-file://keep.txt"}});
    let blocks = json!([{"type":"heading","content":"Heading","children":[{"type":"paragraph",
        "content":[{"type":"text","text":"АБ","styles":{"bold":true}},{"type":"text","text":"ВГ","styles":{"italic":true}}]}]},file]);
    dispatch(
        &mut db,
        "notes:save",
        &[note.clone(), json!(blocks.to_string())],
    )
    .unwrap();
    let read = call(&mut db, "notes:blocks", note.clone());
    assert_eq!(read["blocks"][1]["path"], "1.1");
    assert_eq!(read["blocks"].as_array().unwrap().len(), 2);
    call(
        &mut db,
        "notes:edit-block",
        json!({"id":note,"path":"1.1","ifRevision":read["revision"],"text":"А!Г"}),
    );
    let after = call(&mut db, "notes:read-markdown", note);
    let result: Value = serde_json::from_str(after["content"].as_str().unwrap()).unwrap();
    assert_eq!(result[0]["content"], "Heading");
    assert_eq!(result[1], file);
    let runs = &result[0]["children"][0]["content"];
    assert_eq!(
        runs[0],
        json!({"type":"text","text":"А!","styles":{"bold":true}})
    );
    assert_eq!(
        runs[1],
        json!({"type":"text","text":"Г","styles":{"italic":true}})
    );
}

#[test]
fn reminder_bulk_undo_and_filters() {
    let mut db = database();
    let expired = call(
        &mut db,
        "task:create",
        json!({"title":"Expired","status":"waiting","plannedDate":"2020-01-01","reminderRules":[{"kind":"absolute","at":"2020-01-02T10:00"}]}),
    );
    let span = call(
        &mut db,
        "task:create",
        json!({"title":"Underway","dueDate":"2090-01-01","plannedDate":"2020-01-01"}),
    );
    let plain = task(&mut db, "Plain");
    let closed = call(
        &mut db,
        "task:create",
        json!({"title":"Closed","status":"done","plannedDate":"2020-01-01"}),
    );
    let list_ids = |db: &mut Connection, arg| {
        call(db, "task:list", arg)
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].clone())
            .collect::<Vec<_>>()
    };
    let started = list_ids(&mut db, json!({"started":true}));
    assert!(
        started.contains(&expired["id"]) && started.contains(&span["id"]) && started.len() == 2
    );
    assert_eq!(
        list_ids(&mut db, json!({"view":"today","started":true})),
        started
    );
    let no_next = list_ids(&mut db, json!({"withoutNextReminder":true}));
    assert_eq!(
        list_ids(&mut db, json!({"view":"inbox","withoutNextReminder":true})),
        no_next
    );
    assert!(
        no_next.contains(&expired["id"]) && no_next.contains(&plain["id"]) && no_next.len() == 2
    );

    let ids = json!([expired["id"], plain["id"]]);
    let rule = json!([{"kind":"daily","time":"16:30"}]);
    let change = json!({"ids":ids,"addReminderRules":rule});
    for invalid in [
        json!({"ids":ids,"addReminderRules":[{"kind":"planned"}]}),
        json!({"ids":[expired["id"],closed["id"]],"addReminderRules":rule}),
        json!({"ids":ids,"addReminderRules":rule,"delete":true}),
    ] {
        assert!(dispatch(&mut db, "task:bulk-change", &[invalid]).is_err());
        assert_eq!(call(&mut db, "task:get", expired["id"].clone()), expired);
    }
    assert_eq!(
        call(&mut db, "task:bulk-change", change.clone())["changed"],
        2
    );
    assert_eq!(call(&mut db, "task:bulk-change", change)["changed"], 0);
    assert!(list_ids(&mut db, json!({"withoutNextReminder":true})).is_empty());
    assert_eq!(
        call(&mut db, "task:get", expired["id"].clone())["reminderRules"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    call(&mut db, "task:undo-last-user-action", Value::Null);
    assert_eq!(call(&mut db, "task:get", expired["id"].clone()), expired);
    assert_eq!(call(&mut db, "task:get", plain["id"].clone()), plain);
}
