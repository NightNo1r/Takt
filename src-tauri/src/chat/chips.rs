use serde_json::{json, Value};

fn chips(items: &[Value]) -> Option<Value> {
    let out:Vec<_>=items.iter().take(4).filter_map(|c|{
        let label:String=c["label"].as_str()?.trim().chars().take(40).collect();if label.is_empty(){return None}
        Some(json!({"label":label,"type":"response","responseText":c["responseText"].as_str().filter(|s|!s.trim().is_empty()).unwrap_or(&label)}))
    }).collect();
    (out.len() >= 2).then_some(json!(out))
}
// Small models sometimes print a chip tool invocation or an options list.
pub(super) fn extract(text: &str) -> Option<(String, Value)> {
    for (open, close) in [("[emit_chips:", "]"), ("<emit_chips>", "</emit_chips>")] {
        if let Some(start) = text.find(open) {
            let after = &text[start + open.len()..];
            let mut reader = serde_json::Deserializer::from_str(after).into_iter::<Value>();
            if let Some(Ok(v)) = reader.next() {
                let tail = after[reader.byte_offset()..].trim_start();
                if let Some(rest) = tail.strip_prefix(close) {
                    if let Some(result) = v["chips"].as_array().and_then(|a| chips(a)) {
                        return Some((
                            format!("{}{rest}", &text[..start]).trim().to_owned(),
                            result,
                        ));
                    }
                }
            }
        }
    }
    let lines: Vec<_> = text.lines().collect();
    let start = lines.iter().position(|line| {
        let norm = line
            .trim()
            .trim_matches('*')
            .trim()
            .trim_end_matches(':')
            .trim()
            .to_lowercase();
        matches!(
            norm.as_str(),
            "options"
                | "suggestions"
                | "quick replies"
                | "chips"
                | "response chips"
                | "action chips"
                | "suggested chips"
                | "quick chips"
                | "here are your options"
                | "here are the options"
        )
    })?;
    let mut labels = vec![];
    let mut end = start + 1;
    for (index, line) in lines.iter().enumerate().skip(start + 1) {
        let s = line.trim();
        if s.is_empty() {
            if labels.is_empty() {
                continue;
            }
            break;
        }
        let mut label = s
            .trim_start_matches(['-', '*', '•', '●', '◦', '▪', '▫'])
            .trim();
        if let Some((num, body)) = label.split_once(['.', ')']) {
            if !num.is_empty() && num.bytes().all(|n| n.is_ascii_digit()) {
                label = body.trim();
            }
        }
        if label == s && (s.chars().count() > 48 || s.ends_with(['.', ':', ';'])) {
            break;
        }
        if label.is_empty() {
            continue;
        }
        let label = json!({"label":label.trim_matches(['"','\'','\x60'])});
        if !labels.contains(&label) {
            labels.push(label);
        }
        end = index + 1;
        if labels.len() == 4 {
            break;
        }
    }
    let picked = chips(&labels)?;
    let clean = lines[..start]
        .iter()
        .chain(&lines[end..])
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    Some((clean.trim().to_owned(), picked))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn three_inline_formats() {
        for value in [
            r#"Choose. [emit_chips: {"chips":[{"label":"A"},{"label":"B"}]}]"#,
            r#"Choose. <emit_chips>{"chips":[{"label":"A"},{"label":"B"}]}</emit_chips>"#,
            "Choose.\n**Options:**\n- A\n- B",
        ] {
            let (text, result) = extract(value).unwrap();
            assert_eq!(text, "Choose.");
            assert_eq!(result[1]["responseText"], "B");
        }
    }
}
