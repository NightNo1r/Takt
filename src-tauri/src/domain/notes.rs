use super::*;

const EMPTY_DRAFT: &str = "status='active' AND title='' AND content='' AND created_at IS NOT NULL
    AND created_at<strftime('%Y-%m-%dT%H:%M:%fZ','now','-1 minute')";

fn content_text(block: &Value) -> String {
    if let Some(text) = block["content"].as_str() {
        return text.into();
    }
    block["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["type"] == "text")
        .filter_map(|v| v["text"].as_str())
        .collect()
}

pub(crate) fn title(note: &Value) -> String {
    let stored = note["title"].as_str().unwrap_or("");
    if !stored.is_empty() {
        return stored.to_owned();
    }
    let content = note["content"].as_str().unwrap_or("");
    let title = match serde_json::from_str::<Value>(content) {
        Ok(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| !matches!(b["type"].as_str(), Some("image" | "file")))
            .map(content_text)
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default(),
        Ok(_) => String::new(),
        Err(_) => content
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim_start_matches('#')
            .to_owned(),
    };
    let title = title.trim();
    if title.encode_utf16().count() > 120 {
        format!(
            "{}…",
            String::from_utf16_lossy(&title.encode_utf16().take(120).collect::<Vec<_>>())
        )
    } else {
        title.to_owned()
    }
}

pub(crate) fn markdown(raw: &str) -> String {
    let Ok(Value::Array(blocks)) = serde_json::from_str(raw) else {
        return raw.into();
    };
    let mut lines = Vec::new();
    let mut stack: Vec<_> = blocks.iter().rev().collect();
    while let Some(block) = stack.pop() {
        let text = content_text(block);
        let props = &block["props"];
        let url = props["url"].as_str().unwrap_or("");
        let line = match block["type"].as_str() {
            Some("heading") => format!(
                "{} {text}",
                "#".repeat(props["level"].as_i64().unwrap_or(1).clamp(1, 6) as usize)
            ),
            Some("bulletListItem") => format!("- {text}"),
            Some("numberedListItem") => format!("1. {text}"),
            Some("checkListItem") => format!(
                "- [{}] {text}",
                if props["checked"] == true { "x" } else { " " }
            ),
            Some("codeBlock") => format!(
                "```{}\n{text}\n```",
                props["language"].as_str().unwrap_or("")
            ),
            Some("image") => format!(
                "![{}]({url})",
                props["caption"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| props["name"].as_str().filter(|s| !s.is_empty()))
                    .unwrap_or("image")
            ),
            Some("file") => format!("[{}]({url})", props["name"].as_str().unwrap_or("file")),
            _ => text,
        };
        lines.push(line);
        if let Some(children) = block["children"].as_array() {
            stack.extend(children.iter().rev());
        }
    }
    lines.join("\n").trim().to_owned()
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    // At profile startup no open editor can still save one of these empty drafts.
    db.execute(&format!("DELETE FROM notes WHERE deleted_at IS NOT NULL OR (status='archived' AND updated_at < strftime('%Y-%m-%dT%H:%M:%fZ','now','-30 days')) OR ({EMPTY_DRAFT})"),[])?;
    for note in rows(db, "SELECT id,title,content FROM notes WHERE title<>''", [])? {
        let title = string(&note["title"])?;
        let content = string(&note["content"])?;
        let merged = match serde_json::from_str::<Value>(content) {
            Ok(Value::Array(mut blocks)) => {
                blocks.insert(0,json!({"id":id(),"type":"heading","props":{"textColor":"default","backgroundColor":"default","textAlignment":"left","level":1},
                    "content":[{"type":"text","text":title,"styles":{}}],"children":[]}));
                json!(blocks).to_string()
            }
            Ok(_) => format!("# {title}\n\n{content}"),
            Err(_) if content.trim().is_empty() => format!("# {title}"),
            Err(_) => format!("# {title}\n\n{}", content.trim()),
        };
        db.execute(
            "UPDATE notes SET title='',content=? WHERE id=?",
            params![merged, string(&note["id"])?],
        )?;
    }
    Ok(())
}

pub(super) fn list(db: &Connection) -> Result<Value> {
    let (active, archived): (Vec<_>, Vec<_>) = rows(
        db,
        &format!("SELECT * FROM notes WHERE NOT ({EMPTY_DRAFT}) ORDER BY is_pinned DESC,updated_at DESC,rowid DESC"),
        [],
    )?
    .into_iter()
    .partition(|v| v["status"] != "archived");
    Ok(json!({"active":active,"archived":archived}))
}

fn create(db: &Connection, content: &str) -> Result<Value> {
    Ok(db.query_row("INSERT INTO notes(id,title,content,created_at,updated_at) VALUES (?1,'',?2,?3,?3) RETURNING *",params![id(),content,now()],row_json)?)
}

// Keep CLI input literal while preserving all existing BlockNote blocks on append.
fn paragraphs(text: &str) -> Vec<Value> {
    text.split('\n').map(|line| json!({"type":"paragraph","content":[{"type":"text","text":line.strip_suffix('\r').unwrap_or(line),"styles":{}}]})).collect()
}

fn content_blocks(content: &str) -> Vec<Value> {
    serde_json::from_str(content).unwrap_or_else(|_| paragraphs(content))
}

fn note_revision(note: &Value) -> Result<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::digest::{digest, SHA256};
    // Content catches two writes within SQLite's millisecond timestamp precision.
    Ok(STANDARD.encode(digest(&SHA256, &serde_json::to_vec(note)?).as_ref()))
}

fn check_note(note: &Value, expected: &Value) -> Result<()> {
    ensure!(
        note_revision(note)? == identifier(expected)?,
        "Note revision changed; read the note again"
    );
    Ok(())
}

fn read_note(db: &Connection, key: &str) -> Result<Value> {
    Ok(db.query_row("SELECT * FROM notes WHERE id=?", [key], row_json)?)
}

fn editable(block: &Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some(
            "paragraph"
                | "heading"
                | "bulletListItem"
                | "numberedListItem"
                | "checkListItem"
                | "codeBlock"
                | "quote"
                | "toggleListItem"
        )
    ) && (block["content"].is_string()
        || block["content"].is_null()
        || block["content"]
            .as_array()
            .is_some_and(|runs| runs.iter().all(|run| run["type"] == "text")))
}

fn list_blocks(blocks: &[Value], prefix: &str, result: &mut Vec<Value>) {
    for (index, block) in blocks.iter().enumerate() {
        let path = format!("{prefix}{}", index + 1);
        if editable(block) {
            result.push(json!({"path":path,"type":block["type"],"text":content_text(block)}));
        }
        if let Some(children) = block["children"].as_array() {
            list_blocks(children, &format!("{path}."), result);
        }
    }
}

fn replace_inline(block: &mut Value, text: &str) {
    // Keep unchanged styled runs on both sides of the edit, including Unicode characters.
    let old: Vec<char> = content_text(block).chars().collect();
    let new: Vec<char> = text.chars().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let Some(runs) = block["content"].as_array_mut().filter(|v| !v.is_empty()) else {
        block["content"] = json!([{"type":"text","text":text,"styles":{}}]);
        return;
    };
    let mut start = 0;
    let mut inserted = false;
    runs.retain_mut(|run| {
        let chars: Vec<char> = run["text"].as_str().unwrap_or("").chars().collect();
        let end = start + chars.len();
        let mut kept: String = chars[..prefix.saturating_sub(start).min(chars.len())]
            .iter()
            .collect();
        if !inserted && prefix <= end {
            kept.extend(&new[prefix..new.len() - suffix]);
            inserted = true;
        }
        kept.extend(&chars[(old.len() - suffix).saturating_sub(start).min(chars.len())..]);
        start = end;
        run["text"] = json!(kept);
        !kept.is_empty()
    });
}

fn block_command(db: &Connection, channel: &str, arg: &Value) -> Result<Value> {
    let key = identifier(if channel == "notes:blocks" {
        arg
    } else {
        &arg["id"]
    })?;
    let note = read_note(db, key)?;
    let mut blocks = content_blocks(string(&note["content"])?);
    if channel == "notes:blocks" {
        let mut result = Vec::new();
        list_blocks(&blocks, "", &mut result);
        return Ok(json!({"id":key,"revision":note_revision(&note)?,"blocks":result}));
    }
    check_note(&note, &arg["ifRevision"])?;
    let mut level = Some(&mut blocks);
    let mut path = identifier(&arg["path"])?.split('.').peekable();
    while let Some(part) = path.next() {
        let index = part
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .ok_or_else(|| anyhow!("Invalid block path"))?;
        let block = level
            .take()
            .and_then(|items| items.get_mut(index))
            .ok_or_else(|| anyhow!("Block not found"))?;
        if path.peek().is_some() {
            level = block["children"].as_array_mut();
            continue;
        }
        ensure!(
            editable(block),
            "This block contains non-text content; choose a path from note blocks"
        );
        replace_inline(block, string(&arg["text"])?);
    }
    command(
        db,
        "notes:save",
        &[json!(key), json!(serde_json::to_string(&blocks)?)],
    )
}

pub(super) fn command(db: &Connection, channel: &str, args: &[Value]) -> Result<Value> {
    match channel {
        "notes:list" => return list(db),
        "notes:blocks" | "notes:edit-block" => {
            return block_command(db, channel, args.first().unwrap_or(&Value::Null))
        }
        "notes:create" => {
            let Some(text) = args.first().filter(|v| !v.is_null()) else {
                return create(db, "");
            };
            return create(db, &serde_json::to_string(&paragraphs(string(text)?))?);
        }
        "notes:replace-text" | "notes:append-text" => {
            let key = identifier(args.first().unwrap_or(&Value::Null))?;
            let text = string(args.get(1).unwrap_or(&Value::Null))?;
            if let Some(expected) = args.get(2) {
                check_note(&read_note(db, key)?, expected)?;
            }
            let mut blocks = if channel == "notes:append-text" {
                let current: String =
                    db.query_row("SELECT content FROM notes WHERE id=?", [key], |r| r.get(0))?;
                content_blocks(&current)
            } else {
                Vec::new()
            };
            blocks.extend(paragraphs(text));
            return command(
                db,
                "notes:save",
                &[json!(key), json!(serde_json::to_string(&blocks)?)],
            );
        }
        _ => (),
    }
    let key = identifier(args.first().unwrap_or(&Value::Null))?;
    let result = match channel {
        "notes:get" | "notes:read-markdown" | "notes:duplicate" => {
            let mut note = db
                .query_row("SELECT * FROM notes WHERE id=?", [key], row_json)
                .optional()?
                .unwrap_or_default();
            if note.is_null() {
                return Ok(note);
            }
            if channel == "notes:duplicate" {
                return create(db, string(&note["content"])?);
            }
            if channel == "notes:read-markdown" {
                note["revision"] = json!(note_revision(&note)?);
                note["markdown"] = json!(markdown(string(&note["content"])?));
                note["title"] = json!(title(&note));
            }
            return Ok(note);
        }
        "notes:save" => db.query_row(
            "UPDATE notes SET content=?,updated_at=? WHERE id=? RETURNING *",
            params![string(args.get(1).unwrap_or(&Value::Null))?, now(), key],
            row_json,
        ),
        "notes:archive" | "notes:restore" => db.query_row(
            "UPDATE notes SET status=?,updated_at=? WHERE id=? RETURNING *",
            params![
                if channel == "notes:archive" {
                    "archived"
                } else {
                    "active"
                },
                now(),
                key
            ],
            row_json,
        ),
        "notes:pin" | "notes:unpin" => db.query_row(
            "UPDATE notes SET is_pinned=? WHERE id=? RETURNING *",
            params![channel == "notes:pin", key],
            row_json,
        ),
        "notes:permanent-delete" => {
            return Ok(json!(
                db.execute("DELETE FROM notes WHERE id=?", [key])? > 0
            ))
        }
        _ => bail!("Unknown notes command: {channel}"),
    };
    Ok(result.optional()?.unwrap_or_default())
}

fn file_info(block: &Value) -> Option<Value> {
    let url = block["props"]["url"]
        .as_str()?
        .strip_prefix("untask-file://")?;
    Some(json!({"id":block["id"],"originalName":block["props"]["name"],"storedName":url}))
}

pub(super) fn attach(db: &Connection, note: &str, arg: &Value, url: &Value) -> Result<Value> {
    let current: String =
        db.query_row("SELECT content FROM notes WHERE id=?", [note], |r| r.get(0))?;
    let mut blocks = content_blocks(&current);
    let block =
        json!({"id":id(),"type":"file","props":{"url":url,"name":arg["filename"]},"children":[]});
    let result = file_info(&block).ok_or_else(|| anyhow!("Invalid stored attachment"))?;
    blocks.push(block);
    command(
        db,
        "notes:save",
        &[json!(note), json!(serde_json::to_string(&blocks)?)],
    )?;
    Ok(result)
}

pub(super) fn note_files(db: &Connection, channel: &str, arg: &Value) -> Result<Value> {
    fn visit(blocks: &mut Vec<Value>, result: &mut Vec<Value>, remove: Option<&str>) {
        for mut block in std::mem::take(blocks) {
            let file = file_info(&block);
            let matched = file
                .as_ref()
                .is_some_and(|f| remove.is_some() && f["id"].as_str() == remove);
            if let Some(file) = file {
                result.push(file);
            }
            if let Some(children) = block["children"].as_array_mut() {
                visit(children, result, remove);
                // Removing one file block keeps nested text and other attachments at the same position.
                if matched {
                    blocks.append(children);
                }
            }
            if !matched {
                blocks.push(block);
            }
        }
    }
    let key = identifier(&arg["noteId"])?;
    let current: String =
        db.query_row("SELECT content FROM notes WHERE id=?", [key], |r| r.get(0))?;
    let mut blocks = content_blocks(&current);
    let mut result = Vec::new();
    let remove = if channel.ends_with("remove-note") {
        Some(identifier(&arg["id"])?)
    } else {
        None
    };
    visit(&mut blocks, &mut result, remove);
    if let Some(target) = remove {
        ensure!(
            result.iter().any(|f| f["id"] == target),
            "Attachment not found"
        );
        command(
            db,
            "notes:save",
            &[json!(key), json!(serde_json::to_string(&blocks)?)],
        )?;
        return Ok(json!({"removed":true}));
    }
    Ok(json!(result))
}
