use super::*;

const BOOTSTRAP: &str = "app.bootstrap_completed";
const AI_ENABLED: &str = "ai.enabled";
const CATEGORIES: &[&str] = &["pattern", "progress", "preference", "summary"];
const MEMORY_KEYS: &[(&str, &str)] = &[("identity", "ai_identity"), ("memory", "ai_memory")];
const MEMORY_LIMIT: usize = 15000;
const JOURNAL_DAYS: usize = 90;

fn sensitive(key: &str) -> bool {
    key.starts_with("api_key")
        || key.starts_with("encrypted_ai_")
        || (key.starts_with("ai_") && key.ends_with("_key"))
}

fn seed(db: &Connection) -> Result<String> {
    let name = setting(db, "user.name")?.unwrap_or_default();
    let user = name.trim();
    let who = if user.is_empty() { "the user" } else { user };
    // Single formatting pass keeps user text literal inside the seed.
    Ok(format!(
        include_str!("identity.txt"),
        who = who,
        possessive = format_args!("{who}'s")
    ))
}

fn write_layer(db: &Connection, layer: &str, value: &str, source: &str) -> Result<()> {
    let key = MEMORY_KEYS
        .iter()
        .find(|(k, _)| *k == layer)
        .map(|p| p.1)
        .ok_or_else(|| anyhow!("Unknown memory layer."))?;
    let old = setting(db, key)?.unwrap_or_default();
    if old != value {
        put_setting(db, key, value)?;
        db.execute("INSERT INTO memory_events(id,layer,before,after,source,created_at) VALUES (?,?,?,?,?,?)",
            params![id(),layer,old,value,source,now()])?;
    }
    Ok(())
}

pub(super) fn state(db: &Connection) -> Result<Value> {
    let mut identity = setting(db, "ai_identity")?.unwrap_or_default();
    if identity.trim().is_empty() {
        identity = seed(db)?;
        write_layer(db, "identity", &identity, "system")?;
    }
    Ok(json!({"identity":identity,"memory":setting(db,"ai_memory")?.unwrap_or_default()}))
}

pub(super) fn tokens(text: &str) -> usize {
    (text.split_whitespace().count() * 13).div_ceil(10).max(1)
}

fn update_section(db: &Connection, arg: &Value, source: &str) -> Result<Value> {
    let heading = format!("## {}", identifier(&arg["section"])?);
    let incoming = string(&arg["content"])?.trim();
    let mode = arg
        .get("mode")
        .map(|v| choice(v, &["merge", "replace"]))
        .transpose()?
        .unwrap_or("merge");
    let full = setting(db, "ai_memory")?.unwrap_or_default();
    let mut pos = 0;
    let mut bounds = None;
    // Match an entire level-two heading to avoid modifying similarly named sections.
    for line in full.split_inclusive('\n') {
        if line.trim_end() == heading {
            let start = pos + line.len();
            let rest = &full[start..];
            let end = rest
                .split_inclusive('\n')
                .take_while(|line| !line.starts_with("## "))
                .map(str::len)
                .sum::<usize>()
                + start;
            bounds = Some((pos, start, end));
            break;
        }
        pos += line.len();
    }
    let updated = if let Some((pos, start, end)) = bounds {
        let existing = full[start..end].trim();
        let body = if mode == "merge" && !existing.is_empty() {
            format!("{existing}\n{incoming}")
        } else {
            incoming.to_owned()
        };
        format!(
            "{}\n{heading}\n{body}\n{}",
            full[..pos].trim_end(),
            full[end..].trim_start()
        )
        .trim()
        .to_owned()
    } else if full.trim().is_empty() {
        format!("{heading}\n{incoming}")
    } else {
        format!("{}\n\n{heading}\n{incoming}", full.trim_end())
    };
    let count = tokens(&updated);
    ensure!(count<=MEMORY_LIMIT,"Memory document is ~{count} tokens (hard limit: {MEMORY_LIMIT}). Compact it before writing — consolidate redundant entries, archive inactive sections, remove stale facts.");
    write_layer(db, "memory", &updated, source)?;
    let mut result = json!({"value":updated});
    if count > 8000 {
        result["tokenWarning"]=json!(format!("Memory is now ~{count} tokens. Consider consolidating older entries or archiving inactive sections."));
    }
    Ok(result)
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    if setting(db, "ai_legacy_memory_migrated")?.as_deref() != Some("1") {
        for (old, section) in [("ai_user_profile", "Profile"), ("ai_patterns", "Workflows")] {
            if let Some(content) = setting(db, old)?.filter(|s| !s.trim().is_empty()) {
                match update_section(db, &json!({"section":section,"content":content}), "system") {
                    Err(e) if e.to_string().contains("hard limit") => continue,
                    result => {
                        result?;
                    }
                }
            }
        }
        db.execute(
            "DELETE FROM settings WHERE key IN ('ai_user_profile','ai_patterns','ai_soul')",
            [],
        )?;
        put_setting(db, "ai_legacy_memory_migrated", "1")?;
    }
    if setting(db, "ai_identity_v2_migrated")?.as_deref() != Some("1") {
        let state = state(db)?;
        if [
            "Observe → Assess → Act → Reflect",
            "Focus Shield",
            "How I Operate",
        ]
        .iter()
        .any(|marker| state["identity"].as_str().unwrap_or("").contains(marker))
        {
            write_layer(db, "identity", &seed(db)?, "system")?;
        }
        put_setting(db, "ai_identity_v2_migrated", "1")?;
    }
    Ok(())
}

fn memory_events(db: &Connection, arg: &Value) -> Result<Vec<Value>> {
    let n = limit(arg.get("limit"), 30, 200)?;
    let layer = arg
        .get("layer")
        .map(|v| choice(v, &["identity", "memory", "soul", "profile", "patterns"]))
        .transpose()?;
    rows(db,"SELECT * FROM memory_events WHERE (?1 IS NULL OR layer=?1) ORDER BY created_at DESC,rowid DESC LIMIT ?2",params![layer,n as i64])
}

fn undo(db: &Connection, arg: &Value) -> Result<Value> {
    let steps = limit(arg.get("steps"), 1, 20)?;
    let events = if let Some(v) = arg.get("eventId") {
        let id = identifier(v)?;
        let event = db
            .query_row("SELECT * FROM memory_events WHERE id=?", [id], row_json)
            .optional()?
            .ok_or_else(|| anyhow!("Memory event not found: {id}"))?;
        vec![event]
    } else {
        memory_events(db, &json!({"limit":steps}))?
    };
    let mut ids = Vec::new();
    for event in events {
        let layer = string(&event["layer"])?;
        if MEMORY_KEYS.iter().any(|p| p.0 == layer) {
            write_layer(db, layer, string(&event["before"])?, "user")?;
        }
        ids.push(event["id"].clone());
    }
    Ok(json!({"state":state(db)?,"revertedEventIds":ids}))
}

fn journal(db: &Connection, channel: &str, arg: &Value) -> Result<Value> {
    // Older entries remain searchable in the archive by explicit date range.
    let cutoff = (Utc::now() - chrono::Duration::days(JOURNAL_DAYS as i64))
        .to_rfc3339_opts(SecondsFormat::Millis, true);
    db.execute("INSERT OR IGNORE INTO ai_journal_archive(id,content,category,created_at,archived_at)
        SELECT id,content,category,coalesce(created_at,?1),?1 FROM ai_journal WHERE created_at IS NULL OR created_at<?2",params![now(),cutoff])?;
    db.execute(
        "DELETE FROM ai_journal WHERE created_at IS NULL OR created_at<?",
        [&cutoff],
    )?;
    match channel {
        "journal:write" => {
            let category = arg
                .get("category")
                .map(|v| choice(v, CATEGORIES))
                .transpose()?
                .unwrap_or("summary");
            let body = string(&arg["content"])?.trim();
            ensure!(!body.is_empty(), "Journal entry cannot be empty.");
            Ok(db.query_row("INSERT INTO ai_journal(id,content,category,created_at) VALUES (?,?,?,?) RETURNING *",params![id(),body,category,now()],row_json)?)
        }
        "journal:search" => {
            let pattern = format!("%{}%", string(&arg["query"])?.trim());
            let from = arg.get("fromDate").map(string).transpose()?;
            let to = arg.get("toDate").map(string).transpose()?;
            let n = limit(arg.get("limit"), 20, 50)?;
            let data=rows(db,"SELECT id,content,category,created_at FROM
                (SELECT id,content,category,created_at FROM ai_journal UNION ALL SELECT id,content,category,created_at FROM ai_journal_archive WHERE ?2 < ?5)
                WHERE content LIKE ?1 AND (?2 IS NULL OR created_at>=?2) AND (?3 IS NULL OR created_at<=?3) ORDER BY created_at DESC LIMIT ?4",
                params![pattern,from,to,n as i64,cutoff])?;
            Ok(json!(data))
        }
        _ => {
            let category = arg
                .get("category")
                .map(|v| choice(v, CATEGORIES))
                .transpose()?;
            let n = limit(arg.get("limit"), 10, 50)?;
            let days = limit(
                arg.get("days_back").or_else(|| arg.get("daysBack")),
                JOURNAL_DAYS,
                JOURNAL_DAYS,
            )?;
            let since = (Utc::now() - chrono::Duration::days(days as i64))
                .to_rfc3339_opts(SecondsFormat::Millis, true);
            Ok(
                json!({"entries":rows(db,"SELECT * FROM ai_journal WHERE (?1 IS NULL OR category=?1) AND created_at>=?2 ORDER BY created_at DESC,rowid DESC LIMIT ?3",params![category,since,n as i64])?}),
            )
        }
    }
}

pub(super) fn command(
    db: &Connection,
    channel: &str,
    args: &[Value],
    source: Source,
) -> Result<Value> {
    let arg = args.first().unwrap_or(&Value::Null);
    match channel {
        "settings:get" => {
            let key = string(arg)?;
            Ok(if sensitive(key) {
                Value::Null
            } else {
                json!(setting(db, key)?)
            })
        }
        "settings:set" => {
            let key = string(arg)?;
            ensure!(
                !sensitive(key),
                "Cannot modify sensitive keys via generic settings API."
            );
            let value = string(args.get(1).unwrap_or(&Value::Null))?;
            if matches!(key, DAILY_REMINDERS | board_schedule::BOARD_WEEKDAYS) {
                let parsed = serde_json::from_str(value)?;
                let normalized = board_schedule::write_field(db, key, &parsed)?;
                return Ok(json!({"key":key,"value":normalized}));
            }
            put_setting(db, key, value)?;
            Ok(json!({"key":key,"value":value}))
        }
        "settings:get-all" => Ok(json!(rows(db, "SELECT * FROM settings", [])?
            .into_iter()
            .filter(|v| !sensitive(v["key"].as_str().unwrap_or("")))
            .collect::<Vec<_>>())),
        "settings:get-ai-enabled" => {
            Ok(json!({"enabled":setting(db,AI_ENABLED)?.as_deref()!=Some("false")}))
        }
        "settings:set-ai-enabled" => {
            let enabled = arg["enabled"]
                .as_bool()
                .ok_or_else(|| anyhow!("Expected enabled flag."))?;
            put_setting(db, AI_ENABLED, if enabled { "true" } else { "false" })?;
            Ok(json!({"enabled":enabled}))
        }
        "settings:get-bootstrap-state" | "settings:get-bootstrap-completed" => {
            let completed = setting(db, BOOTSTRAP)?.as_deref() == Some("true");
            Ok(if channel.ends_with("state") {
                json!({"status":if completed{"ready"}else{"onboarding"}})
            } else {
                json!({"completed":completed})
            })
        }
        "settings:mark-bootstrap-completed" => {
            put_setting(db, BOOTSTRAP, "true")?;
            Ok(Value::Null)
        }
        "settings:set-user-name" | "settings:set-identity" => {
            let v = string(arg)?;
            let username = channel.ends_with("user-name");
            ensure!(
                (1..=if username { 120 } else { 4000 }).contains(&v.encode_utf16().count()),
                "Invalid length."
            );
            if username {
                put_setting(db, "user.name", v.trim())?;
            } else if v.trim().is_empty() {
                write_layer(db, "identity", &seed(db)?, source.name())?;
            } else {
                write_layer(db, "identity", v.trim(), source.name())?;
            }
            Ok(Value::Null)
        }
        "settings:get-memory-state" => state(db),
        "settings:update-memory-state" => {
            ensure!(
                arg.get("identity").is_some() || arg.get("memory").is_some(),
                "At least one memory field must be provided."
            );
            for (layer, _) in MEMORY_KEYS {
                if let Some(v) = arg.get(*layer) {
                    let text = string(v)?;
                    if *layer == "identity" && text.trim().is_empty() {
                        write_layer(db, layer, &seed(db)?, source.name())?;
                    } else {
                        write_layer(db, layer, text, source.name())?;
                    }
                }
            }
            state(db)
        }
        "settings:get-memory-history" => Ok(json!({"events":memory_events(db,arg)?})),
        "settings:undo-memory-event" => undo(db, arg),
        "settings:read-journal" | "journal:write" | "journal:search" => journal(db, channel, arg),
        "memory:update-section" => update_section(db, arg, source.name()),
        "settings:get-identity-context-snapshot" => context::snapshot(db, arg),
        "settings:evaluate-memory-promotion" | "settings:confirm-memory-promotion" => {
            let decision = json!({"action":"journal_only","proposedLayer":"identity","proposedEntry":"","confidence":0,"requiresConfirmation":false,"reasons":[],"impactSignals":[]});
            Ok(if channel.starts_with("settings:confirm") {
                json!({"resolved":false,"decision":decision})
            } else {
                decision
            })
        }
        _ => bail!("Unknown settings command: {channel}"),
    }
}
