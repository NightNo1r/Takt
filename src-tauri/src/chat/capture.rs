use super::{atomic, bonsai, provider, runtime, selection::Selection, store, with_db, Result};
use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;
use uuid::Uuid;

use crate::domain::capture_sources::{self, SOURCE_BYTES};
const DRAFT_BYTES: usize = 1024 * 1024;
const MAX_TASKS: usize = 32;

// Optional arrays produced by small models can be absent, empty, or JSON null.
fn null_default<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Proposal {
    title: String,
    evidence: String,
    due_phrase: Option<String>,
    #[serde(skip_serializing)]
    reminder_phrase: Option<String>,
    reminder_interval_minutes: Option<u32>,
    reminder_offset: Option<String>,
    plan_phrase: Option<String>,
    priority: Option<String>,
    recurrence: Option<String>,
    existing_task: Option<String>,
    operation: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    reminder_times: Vec<String>,
    #[serde(default, deserialize_with = "null_default")]
    reminder_rules: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reminder_until_task: Option<usize>,
    question: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Proposals {
    tasks: Vec<Proposal>,
    #[serde(skip_deserializing)]
    uncovered: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Row {
    selected: bool,
    title: String,
    evidence: String,
    date: String,
    time: String,
    interval: String,
    offset: String,
    question: String,
    #[serde(default)]
    priority: String,
    #[serde(default)]
    recurrence: String,
    #[serde(default)]
    plan_date: String,
    #[serde(default)]
    plan_time: String,
    #[serde(default)]
    reminder_times: String,
    #[serde(default)]
    reminder_rules: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reminder_until_task: Option<usize>,
    #[serde(default)]
    operation: String,
    #[serde(default)]
    reference: String,
    #[serde(default)]
    target: Option<Target>,
}

#[derive(Deserialize, Serialize)]
struct Target {
    id: String,
    title: String,
    revision: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Draft {
    id: Uuid,
    revision: u32,
    text: String,
    anchor: Option<DateTime<FixedOffset>>,
    rows: Vec<Row>,
    #[serde(default)]
    retain_source: bool,
    #[serde(default)]
    source_id: Option<Uuid>,
    #[serde(default)]
    uncovered: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    id: Uuid,
    revision: u32,
}

#[derive(Default)]
pub(super) struct Attempts {
    active: Option<(Uuid, tokio::sync::watch::Sender<bool>)>,
    cancelled: Option<Uuid>,
}

impl Attempts {
    fn start(&mut self, id: Uuid) -> Result<tokio::sync::watch::Receiver<bool>> {
        // IPC calls may reach Rust in the opposite order when cancellation is immediate.
        if self.cancelled == Some(id) {
            return Err("Capture cancelled.".into());
        }
        let (tx, rx) = tokio::sync::watch::channel(false);
        self.active = Some((id, tx));
        Ok(rx)
    }

    fn cancel(&mut self, id: Uuid) {
        self.cancelled = Some(id);
        if let Some((active, tx)) = &self.active {
            if *active == id {
                let _ = tx.send(true);
            }
        }
    }
}

fn load(db: &Connection) -> Result<Option<Draft>> {
    let json: Option<String> = db
        .query_row(
            "SELECT draft FROM quick_capture_draft WHERE slot=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json.map(|v| serde_json::from_str(&v)).transpose()?)
}

fn save(db: &Connection, draft: &Draft) -> Result<()> {
    let body = serde_json::to_string(draft)?;
    if body.len() > DRAFT_BYTES || draft.rows.len() > MAX_TASKS {
        return Err("Capture is too large to save.".into());
    }
    // A delayed save cannot replace a newer draft or resurrect a committed capture.
    let count = db.execute(
        "INSERT INTO quick_capture_draft(slot,id,revision,draft)
         SELECT 1,?1,?2,?3 WHERE NOT EXISTS (SELECT 1 FROM quick_capture_receipts WHERE id=?1)
         ON CONFLICT(slot) DO UPDATE SET revision=excluded.revision,draft=excluded.draft
         WHERE id=excluded.id AND (revision<excluded.revision OR (revision=excluded.revision AND draft=excluded.draft))",
        params![draft.id.to_string(),draft.revision,body],
    )?;
    if count != 1 {
        return Err("Capture changed. Reopen the saved draft.".into());
    }
    Ok(())
}

fn current(db: &Connection, rev: &Revision) -> Result<Draft> {
    load(db)?
        .filter(|d| d.id == rev.id && d.revision == rev.revision)
        .ok_or_else(|| "Capture changed. Reopen the saved draft.".into())
}

// Keep original byte spans while folding case and consecutive whitespace for quote matching.
fn quote_chars(text: &str) -> Vec<(char, usize, usize)> {
    let mut chars = Vec::new();
    for (i, c) in text.char_indices() {
        let end = i + c.len_utf8();
        if c.is_whitespace() {
            if !matches!(chars.last(), Some((' ', _, _))) {
                chars.push((' ', i, end));
            }
        } else {
            chars.extend(c.to_lowercase().map(|lower| (lower, i, end)));
        }
    }
    chars
}

fn source_quote<'a>(source: &'a str, phrase: &str) -> Option<&'a str> {
    let phrase = phrase.trim();
    if phrase.is_empty() {
        return None;
    }
    if let Some((i, found)) = source.match_indices(phrase).next() {
        return Some(&source[i..i + found.len()]);
    }
    let wanted = quote_chars(phrase);
    let chars = quote_chars(source);
    let found = chars
        .windows(wanted.len())
        .find(|span| span.iter().zip(&wanted).all(|(a, b)| a.0 == b.0))?;
    Some(&source[found.first()?.1..found.last()?.2])
}

// Show substantive text outside verified quotes so a dropped instruction stays visible.
fn uncovered(source: &str, tasks: &[Proposal]) -> Vec<String> {
    let mut covered = vec![false; source.len()];
    for task in tasks {
        if let Some((start, quote)) = source
            .match_indices(&task.evidence)
            .find(|(i, q)| covered[*i..*i + q.len()].iter().any(|b| !b))
        {
            covered[start..start + quote.len()].fill(true);
        }
    }
    let mut gaps = Vec::new();
    let mut gap = String::new();
    let push = |gap: &mut String, gaps: &mut Vec<String>| {
        let text = gap.trim_matches(|c: char| !c.is_alphanumeric());
        if !text.is_empty()
            && !matches!(
                text.to_lowercase().as_str(),
                "and" | "then" | "and then" | "и" | "а" | "затем" | "потом" | "а потом" | "и затем"
            )
        {
            gaps.push(text.into());
        }
        gap.clear();
    };
    for (i, c) in source.char_indices() {
        if covered[i] {
            if !gap.is_empty() {
                push(&mut gap, &mut gaps);
            }
        } else {
            gap.push(c);
        }
    }
    push(&mut gap, &mut gaps);
    gaps
}

// Capture task numbers are one-based and can only refer to another row.
fn other_row<T>(rows: &[T], index: usize, number: usize) -> Result<&T> {
    number
        .checked_sub(1)
        .filter(|&i| i != index)
        .and_then(|i| rows.get(i))
        .ok_or_else(|| "Choose another task as the reminder cutoff.".into())
}

fn proposals(raw: &str, source: &str) -> Result<Proposals> {
    let mut result: Proposals = serde_json::from_str(raw.trim())
        .map_err(|_| "Return exactly the JSON schema with the specified field types.")?;
    if result.tasks.len() > MAX_TASKS {
        return Err("Expected at most 32 proposed tasks.".into());
    }
    for p in &mut result.tasks {
        if p.title.trim().is_empty() {
            return Err("Give every task a title.".into());
        }
        let evidence = source_quote(source, &p.evidence)
            .ok_or("Evidence must be a contiguous quote copied from the original text, in the same word order.")?;
        p.evidence = evidence.into();
        if let Some(phrase) = &p.due_phrase {
            let original = source_quote(evidence, phrase)
                .ok_or("Copy duePhrase from that task's evidence verbatim. Use null when the task has no date.")?;
            // Ask the extractor to classify daily schedules before the single-date parser sees them.
            let words = original.to_lowercase();
            if words
                .split(|c: char| !c.is_alphabetic())
                .any(|w| matches!(w, "ежедневно" | "daily"))
                || ["каждый день", "every day"]
                    .iter()
                    .any(|marker| words.contains(marker))
            {
                return Err("A daily schedule cannot be a single duePhrase. Use reminderPhrase and daily reminderRules for daily alerts, or recurrence for a repeating task.".into());
            }
            p.due_phrase = Some(original.into());
        }
        for phrase in [&mut p.plan_phrase, &mut p.existing_task]
            .into_iter()
            .flatten()
        {
            *phrase = source_quote(evidence, phrase)
                .ok_or("Copy the plan or task reference from its evidence.")?
                .into();
        }
        if p.priority
            .as_deref()
            .is_some_and(|s| !matches!(s, "none" | "low" | "medium" | "high"))
        {
            return Err("Use a supported task priority.".into());
        }
        if p.operation
            .as_deref()
            .is_some_and(|s| !matches!(s, "create" | "update" | "subtask"))
        {
            return Err("Use create, update or subtask.".into());
        }
        if matches!(p.operation.as_deref(), Some("update" | "subtask")) && p.existing_task.is_none()
        {
            return Err("Quote the existing task reference.".into());
        }
        crate::domain::reminder_times(&json!(p.reminder_times))?;
        crate::domain::reminder_specs(&json!(p.reminder_rules))?;
        // A daily schedule must be backed by this action's own words.
        let daily = p.reminder_rules.iter().any(|rule| rule["kind"] == "daily");
        if p.reminder_rules
            .iter()
            .any(|rule| rule.get("until").is_some())
        {
            return Err(
                "Use reminderUntilTask to identify the event, without generating a timestamp."
                    .into(),
            );
        }
        if p.reminder_until_task.is_some() && !daily {
            return Err("Only daily reminders can use reminderUntilTask.".into());
        }
        if daily || p.reminder_phrase.is_some() {
            let quote = p.reminder_phrase.as_deref().and_then(|s| source_quote(evidence, s))
                .ok_or(r#"For every daily rule, include the required JSON field "reminderPhrase" on its task. Its value must be the exact original words describing the daily schedule."#)?;
            if !daily || p.due_phrase.as_deref() == Some(quote) {
                return Err("Put the daily clock times in reminderRules. Only a separate deadline belongs in duePhrase.".into());
            }
        }
        if p.reminder_interval_minutes
            .is_some_and(|n| !(1..=10080).contains(&n))
        {
            return Err("Use an interval of 1 to 10080 whole minutes, or null.".into());
        }
        if p.reminder_offset
            .as_deref()
            .is_some_and(|s| !matches!(s, "at_due" | "15m" | "1h" | "1d"))
        {
            return Err("Use a supported reminderOffset or null.".into());
        }
    }
    for (index, p) in result.tasks.iter().enumerate() {
        if let Some(number) = p.reminder_until_task {
            if other_row(&result.tasks, index, number)?
                .due_phrase
                .is_none()
            {
                return Err("Use the number of the task with the quoted event deadline.".into());
            }
        }
    }
    result.uncovered = uncovered(source, &result.tasks);
    Ok(result)
}

async fn extract(provider: &provider::Provider, source: &str) -> Result<Proposals> {
    // The model quotes the text. Preview resolves relative dates against the saved capture time.
    let system = include_str!("capture_prompt.txt");
    let raw = provider.capture_json(system, source).await?;
    let (partial, issue) = match proposals(&raw, source) {
        Ok(result) if result.tasks.is_empty() || result.uncovered.is_empty() => return Ok(result),
        Ok(result) => (
            Some(result),
            "Some original text was omitted. Include every requested action and its full evidence."
                .into(),
        ),
        Err(issue) => (None, issue.to_string()),
    };
    // Keep a reviewable partial draft if a single repair cannot cover the remaining text.
    let repair =
        format!("{system}\nCorrect this validation failure in your next JSON response: {issue}");
    let retry = match provider.capture_json(&repair, source).await {
        Ok(raw) => proposals(&raw, source)
            .map_err(|e| format!("The model could not produce a valid capture. {e}").into()),
        Err(error) => Err(error),
    };
    match (partial, retry) {
        (Some(original), Ok(fixed))
            if fixed.uncovered.is_empty() && fixed.tasks.len() >= original.tasks.len() =>
        {
            Ok(fixed)
        }
        (Some(original), _) => Ok(original),
        (None, retry) => retry,
    }
}

// Probe the same parser and repair path using a fixed example with no profile content.
pub(super) async fn probe(provider: &provider::Provider) -> Result<()> {
    let source = "Позвонить завтра в 11:00";
    let proposals = extract(provider, source).await?;
    if proposals.tasks.len() != 1
        || proposals.tasks[0]
            .due_phrase
            .as_deref()
            .is_none_or(|date| !date.contains("11:00"))
    {
        return Err("The model returned JSON but did not extract the test deadline.".into());
    }
    Ok(())
}

async fn generate(app: &AppHandle, draft: Draft) -> Result<Value> {
    draft.anchor.ok_or("Missing capture time.")?;
    if draft.text.trim().is_empty() || draft.text.len() > SOURCE_BYTES {
        return Err("Enter a draft of up to 16 KiB.".into());
    }
    let (kind, model, base, settings) = with_db(app, |db| {
        if store::setting(db, "ai.enabled", "true")? == "false" {
            return Err("The AI assistant is disabled in Settings.".into());
        }
        let kind = store::provider(db)?;
        let model = store::model(db, None)?;
        if model.is_empty() {
            return Err("Choose a model in AI Settings first.".into());
        }
        let base = provider::base_url(db, &kind)?;
        let settings = (kind == "bonsai")
            .then(|| bonsai::Settings::load(db))
            .transpose()?;
        Ok((kind, model, base, settings))
    })?;
    let selected = Selection {
        kind: &kind,
        model: &model,
        base: &base,
        bonsai_settings: settings,
        diffusion: false,
    };
    let (provider, _lease) = selected.connect(app).await?;
    Ok(serde_json::to_value(
        extract(&provider, &draft.text).await?,
    )?)
}

// Reject ambiguous local times; preserve date-only planning and due dates.
fn wall_date(date: &str, time: &str) -> Result<Option<String>> {
    Ok(match (date.is_empty(), time.is_empty()) {
        (true, true) => None,
        (true, false) => return Err("Choose a date for the selected time.".into()),
        (false, true) => Some(NaiveDate::parse_from_str(date, "%Y-%m-%d")?.to_string()),
        (false, false) => {
            let wall =
                NaiveDateTime::parse_from_str(&format!("{}T{}", date, time), "%Y-%m-%dT%H:%M")?;
            Some(
                Local
                    .from_local_datetime(&wall)
                    .single()
                    .ok_or("Choose an unambiguous local time.")?
                    .to_rfc3339(),
            )
        }
    })
}

fn target_revision(db: &Connection, id: &str) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce(max(rowid),0) FROM task_events WHERE task_id=?",
        [id],
        |r| r.get(0),
    )?)
}

fn find_targets(db: &Connection, query: &str) -> Result<Value> {
    let mut stmt = db.prepare("SELECT id,title FROM tasks WHERE deleted_at IS NULL
        AND coalesce(status,'inbox') NOT IN ('done','cancelled') AND instr(takt_lower(title),takt_lower(?))>0
        ORDER BY title,id LIMIT 30")?;
    let rows = stmt.query_map([query.trim()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut targets = Vec::new();
    for row in rows {
        let (id, title) = row?;
        targets.push(Target {
            revision: target_revision(db, &id)?,
            id,
            title,
        });
    }
    Ok(serde_json::to_value(targets)?)
}

fn task(rows: &[Row], index: usize) -> Result<Value> {
    let row = &rows[index];
    let title = row.title.trim();
    if title.is_empty() || !row.question.is_empty() {
        return Err("Review the selected tasks and resolve each question.".into());
    }

    let due = wall_date(&row.date, &row.time)?;
    let plan = wall_date(&row.plan_date, &row.plan_time)?;
    let mut input = json!({});
    if row.operation != "update" {
        input["title"] = title.into();
        input["status"] = "inbox".into();
    }
    if due.is_some() {
        input["dueDate"] = json!(due);
    }
    if plan.is_some() {
        input["plannedDate"] = json!(plan);
    }
    if !row.priority.is_empty() {
        input["priority"] = row.priority.clone().into();
    }
    if !row.recurrence.is_empty() {
        input["recurrence"] = row.recurrence.clone().into();
    }
    if !row.reminder_times.trim().is_empty() {
        let times = row
            .reminder_times
            .split(',')
            .map(str::trim)
            .collect::<Vec<_>>();
        let times = json!(times);
        crate::domain::reminder_times(&times)?;
        input["reminderTimes"] = times;
    }
    let mut rules = row.reminder_rules.clone();
    if let Some(number) = row.reminder_until_task {
        let event = other_row(rows, index, number)?;
        if event.date.is_empty() || event.time.is_empty() {
            return Err("Set the event date and time or clear the reminder cutoff.".into());
        }
        // Freeze the reviewed event time when creating the independent tasks.
        let until = wall_date(&event.date, &event.time)?;
        let mut daily = rules
            .iter_mut()
            .filter(|rule| rule["kind"] == "daily")
            .peekable();
        if daily.peek().is_none() {
            return Err("Only daily reminders can use reminderUntilTask.".into());
        }
        for rule in daily {
            rule["until"] = json!(until);
        }
    }
    if !rules.is_empty() {
        input["reminderRules"] = json!(rules);
    }
    if !row.offset.is_empty() {
        if due.is_none() && row.operation != "update" {
            return Err("Choose a due date for the reminder.".into());
        }
        input["reminderOffset"] = row.offset.clone().into();
    }
    if !row.interval.is_empty() {
        let n: u32 = row.interval.parse()?;
        if !(1..=10080).contains(&n) {
            return Err("Reminder interval must be 1 to 10080 minutes.".into());
        }
        input["reminderIntervalMinutes"] = n.into();
    }
    Ok(input)
}

#[derive(Clone, Copy, PartialEq)]
enum CaptureAction {
    Tasks,
    SourceOnly,
}

fn apply_rows(db: &mut Connection, draft: &Draft) -> Result<Vec<String>> {
    if !draft.uncovered.is_empty() {
        return Err("Review the unprocessed text before saving.".into());
    }
    // Validate every target against the same snapshot before two rows edit the same task.
    let selected: Vec<_> = draft
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.selected)
        .collect();
    for (_, row) in &selected {
        if matches!(row.operation.as_str(), "subtask" | "update") {
            let target = row.target.as_ref().ok_or("Select an existing task.")?;
            let record = crate::domain::dispatch(db, "task:get", &[json!(target.id)])?;
            if target_revision(db, &target.id)? != target.revision
                || record["title"] != target.title
                || matches!(record["status"].as_str(), Some("done" | "cancelled"))
            {
                return Err("The selected task changed. Select it again.".into());
            }
        }
    }
    let group = crate::domain::UserActionGroup::start(db)?;
    let mut ids = Vec::new();
    for (index, row) in selected {
        let mut input = task(&draft.rows, index)?;
        let channel = match row.operation.as_str() {
            "" | "create" => "task:create",
            "update" | "subtask" => {
                let target = row.target.as_ref().ok_or("Select an existing task.")?;
                if row.operation == "subtask" {
                    input["parentId"] = json!(target.id);
                    "task:create"
                } else {
                    if input.as_object().is_none_or(|fields| fields.is_empty()) {
                        return Err("Choose a field to update on the existing task.".into());
                    }
                    input["id"] = json!(target.id);
                    "task:update"
                }
            }
            _ => return Err("Unknown capture action.".into()),
        };
        let record = crate::domain::dispatch(db, channel, &[input])?;
        ids.push(super::field(&record, "id")?.to_owned());
    }
    if ids.is_empty() {
        return Err("Select at least one task.".into());
    }
    group.finish(db)?;
    Ok(ids)
}

fn apply(db: &mut Connection, rev: &Revision, action: CaptureAction) -> Result<Vec<String>> {
    // The receipt, domain history and draft deletion commit together, including after a retry.
    atomic(db, |db| {
        let id = rev.id.to_string();
        let receipt: Option<(u32, String)> = db
            .query_row(
                "SELECT revision,task_ids FROM quick_capture_receipts WHERE id=?",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((revision, ids)) = receipt {
            if revision != rev.revision {
                return Err("A different revision was already applied.".into());
            }
            let ids: Vec<String> = serde_json::from_str(&ids)?;
            // A retry can only repeat its original decision, even after deleting the saved source.
            if ids.is_empty() != (action == CaptureAction::SourceOnly) {
                return Err("A different capture action was already applied.".into());
            }
            return Ok(ids);
        }
        let draft = current(db, rev)?;
        let ids = match action {
            CaptureAction::Tasks => apply_rows(db, &draft)?,
            CaptureAction::SourceOnly => {
                if draft.text.trim().is_empty() || draft.text.len() > SOURCE_BYTES {
                    return Err("Enter a source of up to 16 KiB.".into());
                }
                Vec::new()
            }
        };
        db.execute(
            "INSERT INTO quick_capture_receipts(id,revision,task_ids) VALUES (?,?,?)",
            params![id, rev.revision, serde_json::to_string(&ids)?],
        )?;
        // A reopened source keeps its original identity even when a new capture receipt is issued.
        let mut original_text = None;
        if let Some(source) = draft.source_id {
            let source = source.to_string();
            capture_sources::link(db, &source, &ids)?;
            original_text = Some(db.query_row(
                "SELECT source FROM capture_history WHERE id=?",
                [source],
                |r| r.get::<_, String>(0),
            )?);
        }
        if (draft.retain_source || action == CaptureAction::SourceOnly)
            && original_text.as_deref() != Some(&draft.text)
        {
            db.execute(
                "INSERT INTO capture_history(id,captured_at,source) VALUES (?,?,?)",
                params![
                    id,
                    draft
                        .anchor
                        .unwrap_or_else(|| Local::now().fixed_offset())
                        .to_rfc3339(),
                    draft.text
                ],
            )?;
            capture_sources::link(db, &id, &ids)?;
        }
        db.execute("DELETE FROM quick_capture_draft WHERE id=?", [&id])?;
        Ok(ids)
    })
}

pub(super) async fn route(app: &AppHandle, channel: &str, r: &Value) -> Result<Value> {
    match channel {
        "quick-add:capture-load" => with_db(app, |db| Ok(serde_json::to_value(load(db)?)?)),
        "quick-add:capture-targets" => with_db(app, |db| {
            find_targets(db, r.as_str().ok_or("Expected task title.")?)
        }),
        "quick-add:capture-history" => {
            with_db(app, |db| Ok(capture_sources::list(db, r.as_i64())?))
        }
        "quick-add:capture-forget" => with_db(app, |db| {
            capture_sources::forget(db, r.as_str().ok_or("Select a saved source.")?)?;
            Ok(Value::Null)
        }),
        "quick-add:capture-save" => {
            let draft = serde_json::from_value(r.clone())?;
            with_db(app, |db| save(db, &draft))?;
            Ok(Value::Null)
        }
        "quick-add:capture-generate" => {
            let attempt: Uuid = serde_json::from_value(r["attempt"].clone())?;
            let rev = serde_json::from_value(r["draft"].clone())?;
            let draft = with_db(app, |db| current(db, &rev))?;
            let state = runtime(app);
            let mut rx = state.capture.lock().unwrap().start(attempt)?;
            let result = tokio::select! {
                biased;
                _ = rx.changed() => Err("Capture cancelled.".into()),
                result = generate(app,draft) => result
            };
            let mut active = state.capture.lock().unwrap();
            if active.active.as_ref().is_some_and(|(id, _)| *id == attempt) {
                active.active = None;
            }
            result
        }
        "quick-add:capture-cancel" => {
            let attempt: Uuid = serde_json::from_value(r.clone())?;
            runtime(app).capture.lock().unwrap().cancel(attempt);
            Ok(Value::Null)
        }
        "quick-add:capture-apply" | "quick-add:capture-source-only" => {
            let rev = serde_json::from_value(r.clone())?;
            let action = if channel == "quick-add:capture-apply" {
                CaptureAction::Tasks
            } else {
                CaptureAction::SourceOnly
            };
            let ids = with_db(app, |db| apply(db, &rev, action))?;
            if !ids.is_empty() {
                crate::tasks_changed(app);
            }
            Ok(json!(ids))
        }
        _ => Err("Unknown capture operation.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::tests::{fake, peer};

    #[tokio::test]
    async fn repairs_a_bad_quote_once() {
        let source = "Купить чай";
        let stream = |quote: &str| {
            let raw = json!({"tasks":[{"title":source,"evidence":quote}]}).to_string();
            let delta = json!({"choices":[{"delta":{"content":raw},"finish_reason":"stop"}]});
            format!("200 OK\ndata: {delta}\n\ndata: [DONE]\n\n")
        };
        let (url, requests, worker) = peer(vec![stream("Купить кофе"), stream("купить чай")]);
        let result = extract(&fake("compatible", url), source).await.unwrap();
        worker.join().unwrap();
        assert_eq!(result.tasks[0].evidence, source);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let retry = &requests[1]["body"]["messages"];
        assert!(retry[0]["content"]
            .as_str()
            .unwrap()
            .contains("Evidence must be a contiguous quote"));
        assert_eq!(retry[1]["content"], source);
    }

    #[test]
    fn restores_original_quotes_and_rejects_misattributed_dates() {
        let source = "Завтра   в 11:00 позвонить Анне. Купить чай.";
        let mut reply = json!({"tasks":[{"title":"Позвонить Анне","evidence":"завтра в 11:00 Позвонить Анне","duePhrase":"завтра в 11:00"}]});
        let p = proposals(&reply.to_string(), source).unwrap();
        assert_eq!(p.tasks[0].due_phrase.as_deref(), Some("Завтра   в 11:00"));
        assert_eq!(p.tasks[0].evidence, "Завтра   в 11:00 позвонить Анне");
        assert_eq!(p.uncovered, ["Купить чай"]);
        reply["tasks"][0]["evidence"] = "Купить чай".into();
        assert!(proposals(&reply.to_string(), source).is_err());
        reply["tasks"][0]["evidence"] = "Купить кофе".into();
        assert!(proposals(&reply.to_string(), source).is_err());
    }

    #[test]
    fn capture_bounds_daily_rules() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::domain::initialize(&mut db).unwrap();
        let event = json!({"title":"Exam","selected":true,"date":"2040-06-05","time":"11:45","evidence":"Exam","question":"","interval":"","offset":""});
        let practice = json!({"title":"Study","selected":true,"date":"","time":"","evidence":"Study","question":"","interval":"","offset":"",
            "reminderUntilTask":1,"reminderRules":[{"kind":"daily","time":"10:00"},{"kind":"daily","time":"20:00"}]});
        let mut draft: Draft = serde_json::from_value(
            json!({"id":Uuid::new_v4(),"revision":1,"text":"Exam. Study.","rows":[event,practice]}),
        )
        .unwrap();
        let rev = Revision {
            id: draft.id,
            revision: 1,
        };
        draft.rows[0].time.clear();
        save(&db, &draft).unwrap();
        assert!(apply(&mut db, &rev, CaptureAction::Tasks).is_err());
        let count: i64 = db
            .query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);

        draft.rows[0].time = "11:45".into();
        draft.revision += 1;
        save(&db, &draft).unwrap();
        let ids = apply(
            &mut db,
            &Revision {
                revision: draft.revision,
                ..rev
            },
            CaptureAction::Tasks,
        )
        .unwrap();
        assert_eq!(ids.len(), 2);
        let task = crate::domain::dispatch(&mut db, "task:get", &[json!(ids[1])]).unwrap();
        assert!(
            task["dueDate"].is_null()
                && task["plannedDate"].is_null()
                && task["parentId"].is_null()
        );
        let rules = task["reminderRules"].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        let until: DateTime<FixedOffset> = wall_date("2040-06-05", "11:45")
            .unwrap()
            .unwrap()
            .parse()
            .unwrap();
        for rule in rules {
            assert_eq!(
                rule["until"]
                    .as_str()
                    .unwrap()
                    .parse::<DateTime<FixedOffset>>()
                    .unwrap(),
                until
            );
        }
    }

    #[test]
    fn daily_rules_need_own_quote() {
        let schedule = "каждый день в 9 утра и в 7 вечера";
        let source = format!("Доклад в четверг. Напоминай {schedule} репетировать.");
        let mut reply = json!({"tasks":[{"title":"Репетировать","evidence":format!("Напоминай {schedule} репетировать."),
            "reminderPhrase":schedule,"reminderRules":[{"kind":"daily","time":"09:00"},{"kind":"daily","time":"19:00"}]}]});
        assert!(proposals(&reply.to_string(), &source).is_ok());
        reply["tasks"][0]["evidence"] = json!("Доклад в четверг.");
        assert!(proposals(&reply.to_string(), &source).is_err());
        reply["tasks"][0]["reminderPhrase"] = Value::Null;
        assert!(proposals(&reply.to_string(), &source).is_err());
        let misplaced =
            json!({"tasks":[{"title":"Репетировать","evidence":source,"duePhrase":schedule}]});
        assert!(proposals(&misplaced.to_string(), &source).is_err());
    }

    #[tokio::test]
    async fn repairs_partial_previews() {
        let source = "Купить чай. Забрать заказ.";
        let first = json!({"title":"Купить чай","evidence":"Купить чай."});
        let second = json!({"title":"Забрать заказ","evidence":"Забрать заказ."});
        let stream = |tasks: Value| {
            let raw = json!({"tasks":tasks}).to_string();
            let delta = json!({"choices":[{"delta":{"content":raw},"finish_reason":"stop"}]});
            format!("200 OK\ndata: {delta}\n\ndata: [DONE]\n\n")
        };
        for repair in [json!([first, second]), json!([])] {
            let (url, _, worker) = peer(vec![stream(json!([first])), stream(repair.clone())]);
            let result = extract(&fake("compatible", url), source).await.unwrap();
            worker.join().unwrap();
            assert_eq!(result.tasks[0].title, "Купить чай");
            if repair == json!([]) {
                assert_eq!(result.uncovered, ["Забрать заказ"]);
            } else {
                assert_eq!(result.tasks.len(), 2);
                assert!(result.uncovered.is_empty());
            }
        }
    }

    #[tokio::test]
    #[ignore = "Requires installed Bonsai weights and macOS Metal"]
    async fn installed_bonsai_extracts_tasks() {
        let dir =
            std::env::var("TAKT_BONSAI_TEST_DIR").expect("Provide the installed Bonsai directory.");
        let state = bonsai::State::default();
        let model = bonsai::SMALL.id;
        let (client, _lease) = state
            .connect(std::path::Path::new(&dir), model, 0)
            .await
            .unwrap();
        let p = provider::Provider {
            kind: "bonsai".into(),
            base: bonsai::BASE.into(),
            key: String::new(),
            model: model.into(),
            diffusion: false,
            bonsai_settings: Some(bonsai::Settings::default()),
            client,
        };
        let schedule = extract(&p, "Завтра в 11:00 позвонить Анне. Купить чай.")
            .await
            .unwrap();
        assert_eq!(schedule.tasks.len(), 2);
        assert!(schedule.tasks[0]
            .due_phrase
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains("завтра") && s.contains("11:00")));
        assert!(schedule.tasks[1].title.to_lowercase().contains("чай"));
        let recurring = extract(
            &p,
            "Проверить сборку. Напоминай каждые два часа, пока не выполню.",
        )
        .await
        .unwrap();
        assert_eq!(recurring.tasks.len(), 1);
        assert_eq!(recurring.tasks[0].reminder_interval_minutes, Some(120));
        let rich = extract(
            &p,
            "Подготовить отчёт. Начать завтра, сдать в пятницу. Высокий приоритет.",
        )
        .await
        .unwrap();
        assert_eq!(rich.tasks.len(), 1);
        assert!(rich.tasks[0]
            .plan_phrase
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains("завтра")));
        assert!(rich.tasks[0]
            .due_phrase
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains("пятниц")));
        assert_eq!(rich.tasks[0].priority.as_deref(), Some("high"));
        let exam = extract(&p, "надо подготовиться к экзамену по вождению (он во вторник в 11:45 по мск). Поставь напоминания мне на каждый день в 10 утра и в 20 вечера повторять пдд на pdd.ru").await.unwrap();
        assert_eq!(exam.tasks.len(), 2);
        assert_eq!(exam.tasks[1].reminder_until_task, Some(1));
        assert_eq!(
            exam.tasks[1].reminder_rules,
            [
                json!({"kind":"daily","time":"10:00"}),
                json!({"kind":"daily","time":"20:00"})
            ]
        );
        let unrelated = extract(
            &p,
            "Звонок с Олей во вторник в 14:00. Еще напоминай ежедневно в 9 утра поливать цветы.",
        )
        .await
        .unwrap();
        assert_eq!(unrelated.tasks.len(), 2);
        assert_eq!(
            unrelated.tasks[1].reminder_rules,
            [json!({"kind":"daily","time":"09:00"})]
        );
        assert_eq!(unrelated.tasks[1].reminder_until_task, None);
        state.stop();
    }

    #[test]
    fn cancellation_covers_queued_and_running_attempts() {
        let mut attempts = Attempts::default();
        let first = Uuid::new_v4();
        attempts.cancel(first);
        assert!(attempts.start(first).is_err());
        let next = Uuid::new_v4();
        let running = attempts.start(next).unwrap();
        attempts.cancel(first);
        assert!(!*running.borrow());
        attempts.cancel(next);
        assert!(*running.borrow());
    }

    #[tokio::test]
    async fn preview_sends_only_the_capture_without_tools() {
        let source = "Позвонить завтра";
        let reply = json!({"tasks":[{"title":"Позвонить","evidence":source,"duePhrase":"завтра"}]});
        let event =
            json!({"choices":[{"delta":{"content":reply.to_string()},"finish_reason":"stop"}]});
        let (url, requests, thread) =
            peer(vec![format!("200 OK\ndata: {event}\n\ndata: [DONE]\n\n")]);
        let mut provider = fake("bonsai", url);
        provider.bonsai_settings = Some(bonsai::Settings::default());
        let raw = provider
            .capture_json("Extract JSON.", source)
            .await
            .unwrap();
        assert_eq!(proposals(&raw, source).unwrap().tasks.len(), 1);
        thread.join().unwrap();
        let requests = requests.lock().unwrap();
        let body = &requests[0]["body"];
        assert_eq!(body["temperature"], 0);
        assert!(body.get("tools").is_none());
        assert_eq!(
            body["messages"],
            json!([{"role":"system","content":"Extract JSON."},{"role":"user","content":source}])
        );
        assert!(proposals(&raw, "other text").is_err());
    }

    #[test]
    fn reviews_gaps_targets_and_optional_source() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::domain::initialize(&mut db).unwrap();
        let original = crate::domain::dispatch(
            &mut db,
            "task:create",
            &[json!({"title":"Проект","dueDate":"2040-01-01"})],
        )
        .unwrap();
        let matches = find_targets(&db, "проек").unwrap();
        assert_eq!(matches[0]["id"], original["id"]);
        let id = Uuid::new_v4();
        let row = json!({"selected":true,"title":"Приоритет","evidence":"Приоритет","date":"","time":"","interval":"","offset":"","question":"",
            "operation":"update","priority":"high","target":matches[0]});
        let mut child = row.clone();
        child["title"] = "Подзадача".into();
        child["operation"] = "subtask".into();
        let mut separate = row.clone();
        separate["title"] = "Закупить бумагу".into();
        separate["operation"] = "create".into();
        let mut draft: Draft = serde_json::from_value(
            json!({"id":id,"revision":1,"text":"Приоритет и подзадача","rows":[row,child,separate],
            "retainSource":true,"uncovered":["подзадача"]}),
        )
        .unwrap();
        save(&db, &draft).unwrap();
        let mut rev = Revision { id, revision: 1 };
        assert!(apply(&mut db, &rev, CaptureAction::Tasks)
            .unwrap_err()
            .to_string()
            .contains("unprocessed"));
        draft.uncovered.clear();
        rev.revision += 1;
        draft.revision = rev.revision;
        save(&db, &draft).unwrap();
        crate::domain::dispatch(
            &mut db,
            "task:update",
            &[json!({"id":original["id"],"body":"Changed elsewhere"})],
        )
        .unwrap();
        assert!(apply(&mut db, &rev, CaptureAction::Tasks)
            .unwrap_err()
            .to_string()
            .contains("changed"));
        for row in &mut draft.rows {
            row.target = Some(
                serde_json::from_value(find_targets(&db, "Проект").unwrap()[0].clone()).unwrap(),
            );
        }
        rev.revision += 1;
        draft.revision = rev.revision;
        save(&db, &draft).unwrap();
        let ids = apply(&mut db, &rev, CaptureAction::Tasks).unwrap();
        let parent = crate::domain::dispatch(&mut db, "task:get", &[json!(ids[0])]).unwrap();
        assert_eq!(parent["dueDate"], "2040-01-01");
        assert_eq!(parent["priority"], "high");
        assert_eq!(parent["title"], "Проект");
        let child = crate::domain::dispatch(&mut db, "task:get", &[json!(ids[1])]).unwrap();
        assert_eq!(child["parentId"], ids[0]);
        assert_eq!(
            db.query_row("SELECT source FROM capture_history", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            draft.text
        );
        assert_eq!(ids.len(), 3);
        assert_eq!(apply(&mut db, &rev, CaptureAction::Tasks).unwrap(), ids);
        crate::domain::dispatch(&mut db, "task:undo-last-user-action", &[]).unwrap();
        let tasks = crate::domain::dispatch(&mut db, "task:list", &[]).unwrap();
        assert_eq!(tasks.as_array().unwrap().len(), 1);
        assert_eq!(tasks[0]["body"], "Changed elsewhere");
        assert_ne!(tasks[0]["priority"], "high");
        crate::domain::dispatch(&mut db, "task:redo-last-user-action", &[]).unwrap();
        assert_eq!(
            crate::domain::dispatch(&mut db, "task:list", &[])
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let parent = crate::domain::dispatch(&mut db, "task:get", &[json!(ids[0])]).unwrap();
        assert_eq!(parent["priority"], "high");
        db.execute("DELETE FROM capture_history WHERE id=?", [id.to_string()])
            .unwrap();
        assert_eq!(apply(&mut db, &rev, CaptureAction::Tasks).unwrap(), ids);
        assert_eq!(
            db.query_row("SELECT count(*) FROM capture_history", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn reopened_source_keeps_links() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::domain::initialize(&mut db).unwrap();
        let original = Uuid::new_v4();
        let text = "Call tomorrow";
        db.execute(
            "INSERT INTO capture_history(id,captured_at,source) VALUES(?,?,?)",
            params![original.to_string(), "2040-01-01T23:55:00+03:00", text],
        )
        .unwrap();
        let rev = Revision {
            id: Uuid::new_v4(),
            revision: 1,
        };
        let row = json!({"selected":true,"title":"Call","evidence":text,"date":"","time":"","interval":"","offset":"","question":""});
        let mut draft: Draft = serde_json::from_value(json!({"id":rev.id,"revision":rev.revision,
            "sourceId":original,"text":text,"retainSource":true,"rows":[row]}))
        .unwrap();
        save(&db, &draft).unwrap();
        let ids = apply(&mut db, &rev, CaptureAction::Tasks).unwrap();
        assert_eq!(apply(&mut db, &rev, CaptureAction::Tasks).unwrap(), ids);
        let history = capture_sources::list(&db, None).unwrap();
        assert_eq!(history.as_array().unwrap().len(), 1);
        assert_eq!(history[0]["id"], original.to_string());
        assert_eq!(history[0]["tasks"], json!([{"id":ids[0],"title":"Call"}]));

        // A forgotten original cannot be resurrected by committing an older open draft.
        draft.id = Uuid::new_v4();
        save(&db, &draft).unwrap();
        capture_sources::forget(&db, &original.to_string()).unwrap();
        let stale = Revision {
            id: draft.id,
            revision: draft.revision,
        };
        assert!(apply(&mut db, &stale, CaptureAction::Tasks).is_err());
        assert!(capture_sources::list(&db, None)
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(
            db.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn source_only_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.sqlite");
        let mut db = Connection::open(&path).unwrap();
        crate::domain::initialize(&mut db).unwrap();
        let id = Uuid::new_v4();
        let source = "  Только контекст  ";
        let p = proposals(r#"{"tasks":[]}"#, source).unwrap();
        assert_eq!(p.uncovered, ["Только контекст"]);
        let draft: Draft = serde_json::from_value(
            json!({"id":id,"revision":3,"text":source,"rows":[],"uncovered":p.uncovered}),
        )
        .unwrap();
        save(&db, &draft).unwrap();
        let rev = Revision { id, revision: 3 };
        assert!(apply(
            &mut db,
            &Revision { id, revision: 1 },
            CaptureAction::SourceOnly
        )
        .is_err());
        assert!(apply(&mut db, &rev, CaptureAction::SourceOnly)
            .unwrap()
            .is_empty());
        drop(db);
        let mut db = Connection::open(path).unwrap();
        assert!(load(&db).unwrap().is_none());
        assert!(apply(&mut db, &rev, CaptureAction::SourceOnly)
            .unwrap()
            .is_empty());
        assert!(apply(&mut db, &rev, CaptureAction::Tasks).is_err());
        assert_eq!(
            db.query_row("SELECT source FROM capture_history", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            source
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM task_events", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        db.execute("DELETE FROM capture_history", []).unwrap();
        apply(&mut db, &rev, CaptureAction::SourceOnly).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM capture_history", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn selected_rows_commit_once_and_failed_batches_roll_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.sqlite");
        let mut db = Connection::open(&path).unwrap();
        crate::domain::initialize(&mut db).unwrap();
        let id = Uuid::new_v4();
        let row = json!({"selected":true,"title":"First","evidence":"First","date":"","time":"","interval":"","offset":"","question":""});
        let mut second = row.clone();
        second["question"] = "Choose a date.".into();
        let draft: Draft = serde_json::from_value(
            json!({"id":id,"revision":1,"anchor":"2026-12-01T22:00:00+03:00",
            "text":"First\nSecond","rows":[row,second]}),
        )
        .unwrap();
        save(&db, &draft).unwrap();
        let mut rev = Revision { id, revision: 1 };
        assert!(apply(&mut db, &rev, CaptureAction::Tasks).is_err());
        assert_eq!(
            crate::domain::dispatch(&mut db, "task:list", &[]).unwrap(),
            json!([])
        );
        drop(db);
        let mut db = Connection::open(&path).unwrap();
        // Reinstall the domain SQL functions on the reopened connection.
        crate::domain::initialize(&mut db).unwrap();
        let mut updated = load(&db).unwrap().unwrap();
        assert_eq!(updated.text, "First\nSecond");
        updated.rows[1].selected = false;
        updated.rows[0].title = "Edited".into();
        updated.rows[0].interval = "120".into();
        updated.revision += 1;
        save(&db, &updated).unwrap();
        assert!(save(&db, &draft).is_err());
        assert!(apply(&mut db, &rev, CaptureAction::Tasks).is_err());
        rev.revision = updated.revision;
        let ids = apply(&mut db, &rev, CaptureAction::Tasks).unwrap();
        assert_eq!(ids.len(), 1);
        assert!(load(&db).unwrap().is_none());
        assert_eq!(apply(&mut db, &rev, CaptureAction::Tasks).unwrap(), ids);
        assert!(save(&db, &updated).is_err());
        let tasks = crate::domain::dispatch(&mut db, "task:list", &[]).unwrap();
        assert_eq!(tasks.as_array().unwrap().len(), 1);
        assert_eq!(tasks[0]["title"], "Edited");
        assert_eq!(tasks[0]["reminderIntervalMinutes"], 120);
    }
}
