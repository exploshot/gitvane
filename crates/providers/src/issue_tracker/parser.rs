use super::config::{ValidatedTrackerConnection, validate_issue_id, validate_prefix};
use crate::wire;
use serde_json::Value;
use shared_errors::{Error, Result};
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
const SHORT_HEX_LENGTH: usize = 3;
const LONG_HEX_LENGTH: usize = 6;
const SHORT_COMPONENT_LENGTH: usize = 1;
const LONG_COMPONENT_LENGTH: usize = 2;
const HEX_RADIX: u32 = 16;
const SHORT_COMPONENT_MULTIPLIER: u8 = 0x11;

pub fn parse_issue_preview(
    connection: &ValidatedTrackerConnection,
    requested_id: &str,
    value: &Value,
) -> Result<TrackerIssuePreview> {
    validate_issue_id(requested_id)?;
    let issue_id = at(wire::text(value, "idReadable"), "idReadable")?;
    if issue_id != requested_id {
        return Err(wire::rejected("idReadable"));
    }
    let project = at(wire::object(value, "project"), "project")?;
    let key = at(wire::text(project, "shortName"), "project.shortName")?;
    at(validate_prefix(&key), "project.shortName")?;
    if !issue_id.starts_with(&format!("{key}-")) {
        return Err(wire::rejected("project.shortName"));
    }
    let mut result = TrackerIssuePreview {
        connection_id: connection.connection().connection_id.clone(),
        issue_id,
        summary: at(wire::text(value, "summary"), "summary")?,
        project: TrackerProject {
            key,
            name: at(wire::text(project, "name"), "project.name")?,
            icon: None,
        },
        issue_type: None,
        state: None,
        priority: None,
        assignees: Vec::new(),
        labels: optional_list(value, "tags")?
            .iter()
            .enumerate()
            .map(|(index, tag)| at(wire::text(tag, "name"), &format!("tags[{index}].name")))
            .collect::<Result<Vec<_>>>()?,
        due_date_millis: None,
        resolved_at_millis: at(timestamp(optional_value(value, "resolved")), "resolved")?,
    };
    let mut seen = HashSet::new();
    for (index, field) in optional_list(value, "customFields")?.iter().enumerate() {
        let path = format!("customFields[{index}]");
        let name = at(wire::text(field, "name"), &format!("{path}.name"))?;
        if !matches!(name.as_str(), STATE | PRIORITY | ISSUE_TYPE | ASSIGNEE | DUE_DATE) {
            continue;
        }
        if !seen.insert(name.clone()) {
            return Err(wire::rejected(&format!("{path}.name")));
        }
        let value = optional_value(field, "value");
        let value_path = format!("{path}.value");
        match name.as_str() {
            STATE => result.state = bundle_field(value, &value_path)?,
            PRIORITY => result.priority = bundle_field(value, &value_path)?,
            ISSUE_TYPE => result.issue_type = bundle_field(value, &value_path)?,
            ASSIGNEE => result.assignees = assignees(value, &value_path)?,
            DUE_DATE => result.due_date_millis = at(timestamp(value), &value_path)?,
            _ => return Err(wire::rejected("customFields")),
        }
    }
    Ok(result)
}

fn at<T>(result: Result<T>, path: &str) -> Result<T> {
    result.map_err(|_| Error::ProviderResponseField { field_path: path.to_owned() })
}

pub(super) fn optional_value<'a>(value: &'a Value, field: &str) -> &'a Value {
    match value.get(field) {
        Some(value) => value,
        None => &Value::Null,
    }
}

pub(super) fn optional_list<'a>(value: &'a Value, field: &str) -> Result<&'a [Value]> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(&[]),
        Some(_) => wire::list(value, field).map(Vec::as_slice).map_err(|_| wire::rejected(field)),
    }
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

fn bundle_field(value: &Value, path: &str) -> Result<Option<TrackerField>> {
    if value.is_null() {
        return Ok(None);
    }
    let name = at(wire::text(value, "name"), &format!("{path}.name"))?;
    let color = match at(wire::optional_object(value, "color"), &format!("{path}.color"))? {
        None => None,
        Some(style) => at(
            wire::optional_text(style, "background")
                .and_then(|background| background.map(|raw| color(&raw)).transpose()),
            &format!("{path}.color.background"),
        )?,
    };
    Ok(Some(TrackerField { name, color }))
}

fn color(raw: &str) -> Result<TrackerColor> {
    let hex = raw.strip_prefix('#').ok_or_else(|| wire::rejected("color"))?;
    let component_length = match hex.len() {
        SHORT_HEX_LENGTH => SHORT_COMPONENT_LENGTH,
        LONG_HEX_LENGTH => LONG_COMPONENT_LENGTH,
        _ => return Err(wire::rejected("color")),
    };
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(wire::rejected("color"));
    }
    let component = |index: usize| {
        let start = index * component_length;
        let value = u8::from_str_radix(&hex[start..start + component_length], HEX_RADIX)
            .map_err(|_| wire::rejected("color"))?;
        Ok::<u8, Error>(if component_length == SHORT_COMPONENT_LENGTH {
            value * SHORT_COMPONENT_MULTIPLIER
        } else {
            value
        })
    };
    Ok(TrackerColor { red: component(0)?, green: component(1)?, blue: component(2)? })
}

fn assignees(value: &Value, path: &str) -> Result<Vec<TrackerAssignee>> {
    let values: Vec<&Value> = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Object(_) => vec![value],
        Value::Array(values) if values.len() <= MAX_ASSIGNEES => values.iter().collect(),
        _ => return Err(wire::rejected(path)),
    };
    let mut seen = HashSet::new();
    values
        .into_iter()
        .enumerate()
        .map(|(index, user)| {
            let user_path = format!("{path}[{index}]");
            let login = at(wire::text(user, "login"), &format!("{user_path}.login"))?;
            if !seen.insert(login.clone()) {
                return Err(wire::rejected(&format!("{user_path}.login")));
            }
            Ok(TrackerAssignee {
                login,
                name: at(wire::optional_text(user, "fullName"), &format!("{user_path}.fullName"))?,
                avatar: None,
            })
        })
        .collect()
}
