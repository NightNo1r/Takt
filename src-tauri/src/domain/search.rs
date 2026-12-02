use super::*;

// Drizzle tracks portable tables separately. This revision belongs to Takt's derived indexes.
const INDEX_REVISION: u32 = 1;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    let revision: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        revision <= INDEX_REVISION,
        "Search schema requires a newer version of Takt."
    );
    if revision == INDEX_REVISION {
        return Ok(());
    }
    // A freshly imported database has no derived indexes. Rebuild once inside the migration transaction.
    for (table, cols, active) in [
        ("tasks", &["title", "body", "tags"][..], true),
        ("notes", &["title", "content"][..], true),
        ("chat_messages", &["content"][..], false),
    ] {
        let fts = format!("{table}_fts");
        let fields = cols.join(",");
        let values = |prefix: &str| {
            cols.iter().map(|col|{
            if *col=="tags"{
                format!("coalesce((SELECT group_concat(value,' ') FROM json_each(CASE WHEN json_valid({prefix}.tags) THEN {prefix}.tags ELSE '[]' END)),'')")
            }else{format!("coalesce({prefix}.{col},'')")}
        }).collect::<Vec<_>>().join(",")
        };
        let filter = |prefix: &str| {
            if active {
                format!("WHERE {prefix}.deleted_at IS NULL")
            } else {
                String::new()
            }
        };
        let add = format!(
            "INSERT INTO {fts}(rowid,{fields}) SELECT NEW.rowid,{} {};",
            values("NEW"),
            filter("NEW")
        );
        let del = format!(
            "INSERT INTO {fts}({fts},rowid,{fields}) SELECT 'delete',OLD.rowid,{} {};",
            values("OLD"),
            filter("OLD")
        );
        db.execute_batch(&format!(
            "
            DROP TRIGGER IF EXISTS {fts}_insert;
            DROP TRIGGER IF EXISTS {fts}_update;
            DROP TRIGGER IF EXISTS {fts}_delete;
            DROP TABLE IF EXISTS {fts};
            CREATE VIRTUAL TABLE {fts} USING fts5({fields},content='{table}',content_rowid='rowid');
            CREATE TRIGGER {fts}_insert AFTER INSERT ON {table} BEGIN {add} END;
            CREATE TRIGGER {fts}_update AFTER UPDATE ON {table} BEGIN {del} {add} END;
            CREATE TRIGGER {fts}_delete AFTER DELETE ON {table} BEGIN {del} END;
            INSERT INTO {fts}(rowid,{fields}) SELECT {table}.rowid,{} FROM {table} {};",
            values(table),
            filter(table)
        ))?;
    }
    db.pragma_update(None, "user_version", INDEX_REVISION)?;
    Ok(())
}

pub(super) fn command(
    db: &Connection,
    channel: &str,
    arg: &Value,
    source: Source,
) -> Result<Value> {
    let chat = match channel {
        "search:query" => false,
        "search:chat" if source == Source::Ai => true,
        _ => bail!("Unknown search command: {channel}"),
    };
    if chat || arg["includeChats"] == true {
        prune_chat_history(db)?;
    }
    let q = string(&arg["query"])?;
    ensure!(
        (1..=500).contains(&q.encode_utf16().count()),
        "Query must contain 1 to 500 characters."
    );
    let lim = if chat {
        limit(arg.get("limit"), 10, 50)?
    } else {
        limit(arg.get("limit"), 50, 100)?
    };
    // FTS operators in user input are literal tokens, including embedded quotes.
    let query = q
        .split_whitespace()
        .map(|s| format!("\"{}\"*", s.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ");
    let mut result = execute(db, chat, &query, lim, arg);
    if result.is_err() && !query.is_empty() {
        initialize(db)?;
        result = execute(db, chat, &query, lim, arg);
    }
    result
}

fn execute(db: &Connection, chat: bool, query: &str, lim: usize, arg: &Value) -> Result<Value> {
    if chat {
        let from = arg.get("dateFrom").map(string).transpose()?;
        let to = arg.get("dateTo").map(string).transpose()?;
        let data = if query.is_empty() {
            vec![]
        } else {
            rows(db,"SELECT cm.id,cm.conversation_id,coalesce(c.title,'Unknown Thread') conversation_title,cm.role,cm.created_at,
                snippet(chat_messages_fts,0,'<mark>','</mark>','...',32) snippet
                FROM chat_messages_fts JOIN chat_messages cm ON cm.rowid=chat_messages_fts.rowid LEFT JOIN conversations c ON cm.conversation_id=c.id
                WHERE chat_messages_fts MATCH ?1 AND (?2 IS NULL OR cm.created_at>=?2) AND (?3 IS NULL OR cm.created_at<=?3)
                ORDER BY cm.created_at DESC LIMIT ?4",params![query,from,to,lim as i64])?
        };
        return Ok(json!({"results":data,"total":data.len()}));
    }
    if query.is_empty() {
        return Ok(json!({"results":[],"total":0,"types":[]}));
    }
    // Rank across the requested sources before imposing the single public result limit.
    let mut data = Vec::new();
    let mut types = Vec::new();
    let mut total = 0i64;
    let sources = [
        ("task", "tasks_fts JOIN tasks t ON tasks_fts.rowid=t.rowid",
         "tasks_fts MATCH ?1 AND t.deleted_at IS NULL",
         "t.id,t.parent_id,t.title,t.body,t.status,t.today,t.tags,t.priority,t.due_date,t.planned_date,t.completed_at,t.cancelled_at",
         "tasks_fts", "t.rowid"),
        ("note", "notes_fts JOIN notes n ON notes_fts.rowid=n.rowid",
         "notes_fts MATCH ?1 AND n.status='active' AND n.deleted_at IS NULL",
         "n.id,n.title,n.content", "notes_fts", "n.rowid"),
        ("chat", "chat_messages_fts JOIN chat_messages m ON chat_messages_fts.rowid=m.rowid JOIN conversations c ON c.id=m.conversation_id",
         "chat_messages_fts MATCH ?1 AND m.role IN ('user','assistant')",
         "m.id,m.conversation_id,c.title conversation_title,m.role", "chat_messages_fts", "m.rowid"),
    ];
    for (kind, from, predicate, fields, fts, tie) in sources {
        if kind == "chat" && arg["includeChats"] != true {
            continue;
        }
        let count: i64 = db.query_row(
            &format!("SELECT count(*) FROM {from} WHERE {predicate}"),
            [query],
            |r| r.get(0),
        )?;
        if count == 0 {
            continue;
        }
        total += count;
        types.push(kind);
        let mut hits = rows(
            db,
            &format!(
                "SELECT {fields},'{kind}' type,rank score,
            snippet({fts},-1,'<mark>','</mark>','…',32) snippet FROM {from} WHERE {predicate}
            ORDER BY rank,{tie} LIMIT ?2"
            ),
            params![query, lim as i64],
        )?;
        if kind == "task" {
            for task in &mut hits {
                task["tags"] = json!(tasks::tags(&task["tags"]));
            }
        }
        data.append(&mut hits);
    }
    data.sort_by(|a, b| {
        let rank = |v: &Value| v["score"].as_f64().unwrap_or_default();
        rank(a).total_cmp(&rank(b))
    });
    data.truncate(lim);
    // Keep result groups adjacent so keyboard navigation follows the visible order.
    data.sort_by_key(|v| types.iter().position(|t| v["type"] == *t));
    for hit in &mut data {
        if let Some(fields) = hit.as_object_mut() {
            fields.remove("score");
        }
    }
    Ok(json!({"results":data,"total":total,"types":types}))
}
