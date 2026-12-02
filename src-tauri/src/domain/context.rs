use super::*;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use jiff::{tz::TimeZone as Zone, Timestamp};

fn parse_date(input: &str) -> Option<DateTime<Utc>> {
    if let Ok(date) = DateTime::parse_from_rfc3339(input) {
        return Some(date.with_timezone(&Utc));
    }
    if let Ok(date) = NaiveDate::parse_from_str(input, "%Y-%m-%d") {
        return Some(date.and_hms_opt(0, 0, 0)?.and_utc());
    }
    let v = NaiveDateTime::parse_from_str(input, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(input, "%Y-%m-%dT%H:%M"))
        .ok()?;
    Local
        .from_local_datetime(&v)
        .earliest()
        .map(|d| d.with_timezone(&Utc))
}

fn relative(value: &Value, now: DateTime<Utc>) -> String {
    let Some(date) = value.as_str().and_then(parse_date) else {
        return String::new();
    };
    let minutes = (now - date).num_minutes();
    match minutes {
        ..=0 => "just now".into(),
        1..=59 => format!("{minutes}m ago"),
        60..=1439 => format!("{}h ago", minutes / 60),
        1440..=2879 => "yesterday".into(),
        2880..=10079 => format!("{} days ago", minutes / 1440),
        10080..=20159 => "last week".into(),
        20160..=40319 => format!("{} weeks ago", minutes / 10080),
        40320..=86399 => "last month".into(),
        _ => format!("{} months ago", minutes / 43200),
    }
}

fn today(
    tasks: &[Value],
    inbox: i64,
    now: DateTime<Utc>,
    local_now: &jiff::Zoned,
    cap: usize,
) -> String {
    let mut active: Vec<_> = tasks
        .iter()
        .filter(|v| !matches!(v["status"].as_str(), Some("done" | "cancelled")))
        .collect();
    let local_day = local_now.date();
    let zone = local_now.time_zone();
    let date = |v: &Value| v.as_str().and_then(|s| task_query::in_zone(s, zone));
    let due = |v: &Value| {
        date(&v["dueDate"]).and_then(|t| DateTime::from_timestamp_millis(t.as_millisecond()))
    };
    let is_today = |v: &Value| {
        v["today"] == true
            || ["plannedDate", "dueDate"].iter().any(|key| {
                date(&v[*key]).is_some_and(|t| t.to_zoned(zone.clone()).date() == local_day)
            })
    };
    // A date-only task remains current throughout its day in the user's timezone.
    let is_overdue = |v: &Value| {
        if let Some(day) = v["dueDate"]
            .as_str()
            .filter(|s| s.len() == 10)
            .and_then(|s| s.parse::<jiff::civil::Date>().ok())
        {
            return day < local_day;
        }
        due(v).is_some_and(|d| d < now)
    };
    active.sort_by_cached_key(|v| {
        (
            !is_today(v),
            due(v).map_or(i64::MAX, |d| d.timestamp_millis()),
            match v["priority"].as_str() {
                Some("high") => 0,
                Some("medium") => 1,
                Some("low") => 2,
                _ => 3,
            },
            v["title"].as_str().unwrap_or("").to_lowercase(),
            v["id"].as_str().unwrap_or("").to_owned(),
        )
    });
    let mut lines = vec!["## Today".to_owned()];
    for task in active.iter().filter(|v| is_today(v)).take(cap) {
        let mut annotations = Vec::new();
        if let Some(p) = task["priority"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "none")
        {
            annotations.push(p.to_owned());
        }
        if let Some(d) = task["plannedDate"].as_str() {
            annotations.push(format!("plan:{d}"));
        }
        if let Some(d) = task["dueDate"].as_str().filter(|s| !s.is_empty()) {
            annotations.push(format!("due:{d}"));
        }
        if is_overdue(task) {
            annotations.push("OVERDUE".into());
        }
        if let Some(tags) = task["tags"].as_array().filter(|a| !a.is_empty()) {
            annotations.push(format!(
                "tags:{}",
                tags.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("|")
            ));
        }
        let suffix = if annotations.is_empty() {
            String::new()
        } else {
            format!(" ({})", annotations.join(", "))
        };
        lines.push(format!(
            "- [{}] {}{suffix}",
            task["id"].as_str().unwrap_or(""),
            task["title"].as_str().unwrap_or("")
        ));
    }
    if lines.len() == 1 {
        lines.push("- (empty)".into());
    }
    let overdue = active.iter().filter(|v| is_overdue(v)).count();
    let soon = active
        .iter()
        .filter(|v| due(v).is_some_and(|d| d > now && d - now <= chrono::Duration::days(1)))
        .count();
    lines.push(format!(
        "\nActive: {} | Inbox: {inbox} | Overdue: {overdue} | Due soon: {soon}",
        active.len()
    ));
    lines.join("\n")
}

fn notes_section(notes: &[Value], now: DateTime<Utc>, cap: usize) -> String {
    let mut lines = Vec::new();
    for note in notes
        .iter()
        .filter(|n| n["title"].as_str().is_some_and(|s| !s.trim().is_empty()))
        .take(cap)
    {
        let age = relative(&note["updatedAt"], now);
        let suffix = if age.is_empty() {
            String::new()
        } else {
            format!(" (updated {age})")
        };
        lines.push(format!(
            "- [{}] {}{suffix}",
            note["id"].as_str().unwrap_or(""),
            note["title"].as_str().unwrap_or("")
        ));
    }
    let n = lines.len();
    if n == 0 {
        String::new()
    } else {
        format!(
            "## Notes\n{n} active note{}:\n{}",
            if n == 1 { "" } else { "s" },
            lines.join("\n")
        )
    }
}

pub(super) fn snapshot(db: &Connection, arg: &Value) -> Result<Value> {
    let ctx = &arg["liveContext"];
    let stored = tasks::list(db, &Value::Null)?;
    let inbox = ctx["inboxCount"]
        .as_i64()
        .unwrap_or_else(|| stored.iter().filter(|t| t["status"] == "inbox").count() as i64);
    let tasks = ctx["tasks"].as_array().unwrap_or(&stored);
    let current = match ctx["now"].as_str() {
        Some(s) => parse_date(s).ok_or_else(|| anyhow!("Invalid context time."))?,
        None => Utc::now(),
    };
    let local = Zone::system();
    let zone_name = ctx["timezone"]
        .as_str()
        .or_else(|| local.iana_name())
        .unwrap_or("UTC");
    let tz = Zone::get(zone_name).unwrap_or(local.clone());
    let local_date = Timestamp::from_millisecond(current.timestamp_millis())?.to_zoned(tz);
    let meta = format!(
        "## Now\n{} ({zone_name})\nToday: {}. Tomorrow: {}.",
        local_date.strftime("%A, %B %-d, %Y at %-I:%M %p"),
        local_date.date(),
        local_date.date().tomorrow()?
    );
    let memory = settings::state(db)?;
    let slim = arg["isSlimMode"] == true;
    let cap = if slim { 5 } else { 10 };
    let short_identity;
    let identity = if slim {
        let user = setting(db, "user.name")?.unwrap_or_default();
        let possessive = if user.trim().is_empty() {
            "the user's".into()
        } else {
            format!("{}'s", user.trim())
        };
        short_identity = format!(include_str!("slim_identity.txt"), possessive = possessive);
        short_identity.as_str()
    } else {
        memory["identity"].as_str().unwrap_or("")
    };
    let knowledge = memory["memory"].as_str().unwrap_or("").trim();
    let knowledge = if slim || knowledge.is_empty() {
        String::new()
    } else {
        format!("## Knowledge\n\n{knowledge}")
    };
    let today = today(tasks, inbox, current, &local_date, cap);
    let notes = if let Some(items) = ctx["notes"].as_array() {
        notes_section(items, current, cap)
    } else {
        let all = notes::list(db)?;
        let mut notes = all["active"].as_array().cloned().unwrap_or_default();
        for n in &mut notes {
            n["title"] = json!(notes::title(n));
        }
        notes_section(&notes, current, cap)
    };
    let rules = include_str!("tooling.txt");
    let format = include_str!("formatting.txt");
    let mut sections = vec![
        meta.as_str(),
        "---",
        "<user_identity>",
        identity,
        "</user_identity>",
    ];
    if !knowledge.is_empty() {
        sections.extend([
            "---",
            "<user_knowledge>",
            knowledge.as_str(),
            "</user_knowledge>",
        ]);
    }
    sections.extend(["---", "<user_tasks>", today.as_str(), "</user_tasks>"]);
    if !notes.is_empty() {
        sections.extend(["---", "<user_notes>", notes.as_str(), "</user_notes>"]);
    }
    sections.extend(["---", rules, "---", format]);
    let compiled = sections.join("\n\n");
    let count = settings::tokens(&compiled);
    let sections=[
        ("now","Now",meta.as_str()),("identity","Identity",identity),("knowledge","Knowledge",knowledge.as_str()),
        ("today","Today",today.as_str()),("notes","Notes",notes.as_str()),("tooling","Tool Use",rules),("formatting","Formatting Rules",format),
    ].map(|(id,title,text)|json!({"id":id,"title":title,"estimatedTokens":settings::tokens(text),"included":!text.is_empty(),"truncated":false,"snippetIds":[]}));
    Ok(
        json!({"generatedAt":current.to_rfc3339_opts(SecondsFormat::Millis,true),"timezone":zone_name,
        "tokenBudget":count,"estimatedTotalTokens":count,"sectionOrder":["now","identity","knowledge","today","notes","tooling","formatting"],
        "sections":sections,"compiledPrompt":compiled}),
    )
}
