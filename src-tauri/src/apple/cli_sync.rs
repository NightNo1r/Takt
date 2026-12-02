use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

pub(super) fn configure(
    channel: &str,
    arg: &Value,
    call: impl Fn(&str, &[Value]) -> Result<Value>,
) -> Result<Value> {
    let service = crate::field(arg, "service")?;
    ensure!(
        matches!(service, "calendar" | "reminders"),
        "Unknown sync service"
    );
    let operation = |name, args: &[Value]| call(&format!("{service}:{name}"), args);
    if channel == "cli:sync-off" {
        return operation("toggle", &[json!(false)]);
    }
    let status = operation("get-status", &[])?;
    if status["authorized"] != true {
        let pane = if service == "calendar" {
            "Calendars"
        } else {
            "Reminders"
        };
        let access = operation("request-access", &[])?;
        ensure!(
            access["granted"] == true,
            "Allow Takt in System Settings → Privacy & Security → {pane}."
        );
    }
    if channel == "cli:sync-sources" {
        return operation("list-sources", &[]);
    }
    let source = arg
        .get("sourceId")
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .context("Expected an account ID")
        })
        .transpose()?;
    let linked = status["hasLinkedList"] == true || status["calendarId"].is_string();
    if linked {
        ensure!(
            source.is_none_or(|id| status["sourceId"] == id),
            "This service has a linked target. To change accounts, reconnect in Takt Settings."
        );
        if status["enabled"] == true {
            return Ok(Value::Null);
        }
        // Resume by container ID even if the cached account could create a replacement.
        return operation("resume", &[]);
    }
    let source = source.with_context(|| format!(
        "Run 'takt sync sources {service}', then 'takt sync on {service} --source ID' to choose an account."
    ))?;
    let accounts = operation("list-sources", &[])?;
    ensure!(
        accounts
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["id"] == source)),
        "Account unavailable. Run 'takt sync sources {service}' to list writable accounts."
    );
    operation("toggle", &[json!(true), json!(source)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn enable_only_the_selected_service_and_account() {
        for service in ["calendar", "reminders"] {
            let calls = RefCell::new(Vec::new());
            let mock = |op: &str, args: &[Value]| {
                let name = op.strip_prefix(&format!("{service}:")).unwrap();
                calls.borrow_mut().push((name.to_owned(), args.to_vec()));
                Ok(match name {
                    "get-status" => json!({"enabled":false,"authorized":false}),
                    "request-access" => json!({"granted":true}),
                    "list-sources" => json!([{"id":"test","title":"Test"}]),
                    "toggle" => Value::Null,
                    _ => panic!("unexpected {op}"),
                })
            };
            let args = json!({"service":service});
            assert!(configure("cli:sync-on", &args, mock)
                .unwrap_err()
                .to_string()
                .contains("--source"));
            assert!(configure(
                "cli:sync-on",
                &json!({"service":service,"sourceId":"missing"}),
                mock
            )
            .is_err());
            assert!(!calls.borrow().iter().any(|(op, _)| op == "toggle"));
            configure(
                "cli:sync-on",
                &json!({"service":service,"sourceId":"test"}),
                mock,
            )
            .unwrap();
            assert_eq!(
                calls.borrow().last().unwrap().1,
                vec![json!(true), json!("test")]
            );
            calls.borrow_mut().clear();
            configure("cli:sync-off", &args, mock).unwrap();
            assert_eq!(
                calls.into_inner(),
                vec![("toggle".to_owned(), vec![json!(false)])]
            );
        }
    }

    #[test]
    fn resume_never_creates_a_replacement() {
        let args = json!({"service":"calendar"});
        let mock = |op: &str, _: &[Value]| match op {
            "calendar:get-status" => {
                Ok(json!({"authorized":true,"calendarId":"old","sourceId":"stored"}))
            }
            "calendar:resume" => anyhow::bail!("Linked target unavailable; reconnect in Settings"),
            _ => panic!("unexpected {op}"),
        };
        assert!(configure("cli:sync-on", &args, mock)
            .unwrap_err()
            .to_string()
            .contains("reconnect"));
        assert!(configure(
            "cli:sync-on",
            &json!({"service":"calendar","sourceId":"other"}),
            mock
        )
        .unwrap_err()
        .to_string()
        .contains("change accounts"));
        let denied = |op: &str, _: &[Value]| match op {
            "calendar:get-status" => Ok(json!({"authorized":false})),
            "calendar:request-access" => Ok(json!({"granted":false})),
            _ => panic!("unexpected {op}"),
        };
        assert!(configure("cli:sync-on", &args, denied)
            .unwrap_err()
            .to_string()
            .contains("Privacy"));
    }
}
