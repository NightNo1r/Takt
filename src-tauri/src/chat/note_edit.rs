use super::{field, Result};
use serde_json::{json, Value};

fn nonempty<'a>(input: &'a Value, key: &str) -> Result<&'a str> {
    input[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("Missing {key}.").into())
}
fn paragraphs(text: &str) -> Vec<Value> {
    text.lines()
        .map(|line| json!({"type":"paragraph","content":[{"type":"text","text":line,"styles":{}}]}))
        .collect()
}

// Keep existing BlockNote links, checkboxes, images and styles outside the edit.
pub(super) fn edit(raw: &str, markdown: &str, request: &Value) -> Result<String> {
    let action = field(request, "action")?;
    if action == "rewrite" {
        return Ok(nonempty(request, "content")?.to_owned());
    }
    let blocks = serde_json::from_str::<Vec<Value>>(raw).ok();
    if action == "append" {
        let text = nonempty(request, "content")?;
        if let Some(mut blocks) = blocks {
            blocks.extend(paragraphs(text));
            return Ok(json!(blocks).to_string());
        }
        return Ok(if raw.is_empty() || raw.ends_with('\n') {
            format!("{raw}{text}")
        } else {
            format!("{raw}\n\n{text}")
        });
    }
    let target = nonempty(request, "target")?;
    let replacement = request["replacement"]
        .as_str()
        .ok_or("Missing replacement text.")?;
    if !markdown.contains(target) {
        return Err("Note replace target was not found.".into());
    }
    let Some(mut blocks) = blocks else {
        return Ok(markdown.replacen(target, replacement, 1));
    };
    let rendered: Vec<_> = blocks
        .iter()
        .map(|b| crate::domain::block_markdown(&json!([b]).to_string()))
        .collect();
    let joined = rendered.join("\n");
    let start = joined
        .find(target)
        .ok_or("The target crosses a structured block boundary. Choose a smaller passage.")?;
    let end = start + target.len();
    let mut offset = 0;
    let mut first = None;
    let mut last = None;
    for (index, line) in rendered.iter().enumerate() {
        let next = offset + line.len();
        if first.is_none() && start <= next {
            first = Some((index, offset));
        }
        if end <= next {
            last = Some((index, next));
            break;
        }
        offset = next + 1;
    }
    let (begin, from) = first.ok_or("Invalid note range.")?;
    let (finish, to) = last.ok_or("Invalid note range.")?;
    if begin == finish && replace_run(&mut blocks[begin], target, replacement) {
        return Ok(json!(blocks).to_string());
    }
    let changed = format!("{}{replacement}{}", &joined[from..start], &joined[end..to]);
    blocks.splice(begin..=finish, paragraphs(&changed));
    Ok(json!(blocks).to_string())
}
fn replace_run(block: &mut Value, target: &str, replacement: &str) -> bool {
    if let Some(items) = block["content"].as_array_mut() {
        for run in items {
            if let Some(text) = run["text"].as_str().filter(|s| s.contains(target)) {
                run["text"] = text.replacen(target, replacement, 1).into();
                return true;
            }
        }
    }
    block["children"].as_array_mut().is_some_and(|children| {
        children
            .iter_mut()
            .any(|b| replace_run(b, target, replacement))
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_edits_keep_embedded_files_and_styles() {
        let blocks = json!([{"id":"a","type":"file","props":{"url":"untask-file://document","name":"spec"}},{"id":"b","type":"heading","content":[{"type":"text","text":"old title","styles":{"bold":true}}]}]);
        let raw = blocks.to_string();
        let md = crate::domain::block_markdown(&raw);
        let s = edit(
            &raw,
            &md,
            &json!({"action":"replace","target":"old","replacement":"new"}),
        )
        .unwrap();
        let data: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(data[0], blocks[0]);
        assert_eq!(data[1]["content"][0]["styles"], json!({"bold":true}));
        assert_eq!(data[1]["content"][0]["text"], "new title");
        let s = edit(&raw, &md, &json!({"action":"append","content":"new line"})).unwrap();
        let data: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(data[0], blocks[0]);
        assert_eq!(data[1], blocks[1]);
    }
}
