use super::config::{ValidatedTrackerConnection, validate_issue_id, validate_prefix};
use crate::wire::{self, invalid};
use serde_json::Value;
use shared_errors::Result;
use shared_types::{
    TrackerAssignee, TrackerColor, TrackerField, TrackerIssuePreview, TrackerProject,
};
use std::collections::HashSet;

const MAX_DATE_MILLIS: i64 = 8_640_000_000_000_000;
const MAX_ASSIGNEES: usize = 64;
const STATE: &str = "State";
const PRIORITY: &str = "Priority";
const ISSUE_TYPE: &str = "Type";
const ASSIGNEE: &str = "Assignee";
const DUE_DATE: &str = "Due Date";

pub fn parse_issue_preview(
    connection: &ValidatedTrackerConnection,
    requested_id: &str,
    value: &Value,
) -> Result<TrackerIssuePreview> {
    validate_issue_id(requested_id)?;
    let issue_id = wire::text(value, "idReadable")?;
    if issue_id != requested_id {
        return Err(invalid("issue tracker returned a different issue"));
    }
    let project = wire::object(value, "project")?;
    let key = wire::text(project, "shortName")?;
    validate_prefix(&key)?;
    if !issue_id.starts_with(&format!("{key}-")) {
        return Err(invalid("issue tracker project does not match its issue"));
    }
    let mut result = TrackerIssuePreview {
        connection_id: connection.connection().connection_id.clone(),
        issue_id,
        summary: wire::text(value, "summary")?,
        project: TrackerProject { key, name: wire::text(project, "name")?, icon: None },
        issue_type: None,
        state: None,
        priority: None,
        assignees: Vec::new(),
        labels: match value.get("tags") {
            None => Vec::new(),
            Some(_) => wire::list(value, "tags")?
                .iter()
                .map(|tag| wire::text(tag, "name"))
                .collect::<Result<Vec<_>>>()?,
        },
        due_date_millis: None,
        resolved_at_millis: timestamp(wire::present(value, "resolved")?)?,
    };
    let mut seen = HashSet::new();
    for field in wire::list(value, "customFields")? {
        let name = wire::text(field, "name")?;
        if !matches!(name.as_str(), STATE | PRIORITY | ISSUE_TYPE | ASSIGNEE | DUE_DATE) {
            continue;
        }
        if !seen.insert(name.clone()) {
            return Err(wire::rejected("customFields"));
        }
        let value = wire::present(field, "value")?;
        match name.as_str() {
            STATE => result.state = bundle_field(value)?,
            PRIORITY => result.priority = bundle_field(value)?,
            ISSUE_TYPE => result.issue_type = bundle_field(value)?,
            ASSIGNEE => result.assignees = assignees(value)?,
            DUE_DATE => result.due_date_millis = timestamp(value)?,
            _ => return Err(wire::rejected("customFields")),
        }
    }
    Ok(result)
}

fn timestamp(value: &Value) -> Result<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    let millis = value.as_i64().ok_or_else(|| wire::rejected("timestamp"))?;
    if !(-MAX_DATE_MILLIS..=MAX_DATE_MILLIS).contains(&millis) {
        return Err(wire::rejected("timestamp"));
    }
    Ok(Some(millis))
}

fn bundle_field(value: &Value) -> Result<Option<TrackerField>> {
    if value.is_null() {
        return Ok(None);
    }
    let name = wire::text(value, "name")?;
    let color = match wire::optional_object(value, "color")? {
        None => None,
        Some(style) => {
            wire::optional_text(style, "background")?.map(|raw| color(&raw)).transpose()?
        }
    };
    Ok(Some(TrackerField { name, color }))
}

fn color(raw: &str) -> Result<TrackerColor> {
    let hex = raw.strip_prefix('#').ok_or_else(|| wire::rejected("color"))?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(wire::rejected("color"));
    }
    let component =
        |start| u8::from_str_radix(&hex[start..start + 2], 16).map_err(|_| wire::rejected("color"));
    Ok(TrackerColor { red: component(0)?, green: component(2)?, blue: component(4)? })
}

fn assignees(value: &Value) -> Result<Vec<TrackerAssignee>> {
    let values: Vec<&Value> = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Object(_) => vec![value],
        Value::Array(values) if values.len() <= MAX_ASSIGNEES => values.iter().collect(),
        _ => return Err(wire::rejected("Assignee")),
    };
    let mut seen = HashSet::new();
    values
        .into_iter()
        .map(|user| {
            let login = wire::text(user, "login")?;
            if !seen.insert(login.clone()) {
                return Err(wire::rejected("Assignee"));
            }
            Ok(TrackerAssignee {
                login,
                name: wire::optional_text(user, "fullName")?,
                avatar: None,
            })
        })
        .collect()
}
