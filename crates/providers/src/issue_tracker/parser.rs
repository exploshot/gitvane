use super::config::{ValidatedTrackerConnection, validate_issue_id, validate_prefix};
use crate::wire;
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::{
    IssueComment, IssueCustomField, IssueDetails, IssueRelation, IssueSource, TrackerAssignee,
    TrackerColor, TrackerField, TrackerIssuePreview, TrackerLatestComment, TrackerLinkedIssue,
    TrackerProject, TrackerStateCategory, TrackerSubtaskProgress,
};
use std::collections::HashSet;

const MAX_DATE_MILLIS: i64 = 8_640_000_000_000_000;
const MAX_ASSIGNEES: usize = 64;
const MAX_TAGS: usize = 64;
const MAX_LINK_GROUPS: usize = 32;
const MAX_LINKED_ISSUES: usize = 64;
pub(super) const MAX_COMMENTS: usize = 128;
const MAX_COMMENT_COUNT: u64 = 1_000_000;
const MAX_PERIOD_MINUTES: u64 = 10_000_000;
const MAX_DESCRIPTION_BYTES: usize = wire::MAX_PROSE_BYTES;
const MAX_DESCRIPTION_EXCERPT_BYTES: usize = 4_096;
const DESCRIPTION_EXCERPT_LINES: usize = 3;
const STATE: &str = "State";
const OPEN_STATE_NAMES: &[&str] = &["Open", "Submitted", "New", "To do", "Reopened"];
const ACTIVE_STATE_NAMES: &[&str] = &["In Progress", "In Review", "Implementation", "In Testing"];
const PRIORITY: &str = "Priority";
const ISSUE_TYPE: &str = "Type";
const ASSIGNEE: &str = "Assignee";
const DUE_DATE: &str = "Due Date";
const ESTIMATION: &str = "Estimation";
const SPENT_TIME: &str = "Spent time";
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
    let comment_count = comment_count(value)?;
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
        state_category: TrackerStateCategory::Open,
        priority: None,
        assignees: Vec::new(),
        labels: bounded_optional_list(value, "tags", MAX_TAGS)?
            .iter()
            .enumerate()
            .map(|(index, tag)| at(wire::text(tag, "name"), &format!("tags[{index}].name")))
            .collect::<Result<Vec<_>>>()?,
        due_date_millis: None,
        resolved_at_millis: at(timestamp(optional_value(value, "resolved")), "resolved")?,
        description_excerpt: description_excerpt(value)?,
        reporter: optional_user(value, "reporter", "reporter")?,
        created_at_millis: at(timestamp(optional_value(value, "created")), "created")?,
        updated_at_millis: at(timestamp(optional_value(value, "updated")), "updated")?,
        linked_issues: linked_issues(value)?,
        subtask_progress: subtask_progress(value)?,
        estimate_minutes: None,
        spent_minutes: None,
        comment_count,
        latest_comment: latest_comment(value, comment_count)?,
        details: None,
    };
    let mut seen = HashSet::new();
    for (index, field) in optional_list(value, "customFields")?.iter().enumerate() {
        let path = format!("customFields[{index}]");
        let name = at(wire::text(field, "name"), &format!("{path}.name"))?;
        if !matches!(
            name.as_str(),
            STATE | PRIORITY | ISSUE_TYPE | ASSIGNEE | DUE_DATE | ESTIMATION | SPENT_TIME
        ) {
            continue;
        }
        if !seen.insert(name.clone()) {
            return Err(wire::rejected(&format!("{path}.name")));
        }
        let value = optional_value(field, "value");
        let value_path = format!("{path}.value");
        match name.as_str() {
            STATE => {
                result.state = bundle_field(value, &value_path)?;
                result.state_category =
                    state_category(field, value, &value_path, result.resolved_at_millis)?;
            }
            PRIORITY => result.priority = bundle_field(value, &value_path)?,
            ISSUE_TYPE => result.issue_type = bundle_field(value, &value_path)?,
            ASSIGNEE => result.assignees = assignees(value, &value_path)?,
            DUE_DATE => result.due_date_millis = at(timestamp(value), &value_path)?,
            ESTIMATION => result.estimate_minutes = period_minutes(value, &value_path)?,
            SPENT_TIME => result.spent_minutes = period_minutes(value, &value_path)?,
            _ => return Err(wire::rejected("customFields")),
        }
    }
    if result.resolved_at_millis.is_some() {
        result.state_category = TrackerStateCategory::Closed;
    }
    if value.get("description").is_some()
        || value.get("comments").is_some()
        || value.get("commentsCount").is_some()
        || value.get("links").is_some()
    {
        result.details = Some(issue_details(value, &result)?);
    }
    Ok(result)
}

fn issue_details(value: &Value, preview: &TrackerIssuePreview) -> Result<IssueDetails> {
    let description = match value.get("description") {
        None | Some(Value::Null) => None,
        Some(Value::String(_)) => Some(at(wire::prose(value, "description"), "description")?),
        Some(_) => return Err(wire::rejected("description")),
    };
    let comments = match value.get("comments") {
        None => None,
        Some(Value::Array(rows)) if rows.len() > MAX_COMMENTS => None,
        Some(_) => {
            let rows = optional_list(value, "comments")?;
            if preview.comment_count != Some(rows.len() as u64)
                || rows.len() > MAX_COMMENTS
                || rows.iter().any(|row| row.get("text").is_none())
            {
                None
            } else {
                Some(
                    rows.iter()
                        .enumerate()
                        .map(|(index, row)| {
                            let path = format!("comments[{index}]");
                            let created_at_millis = at(
                                timestamp(optional_value(row, "created")),
                                &format!("{path}.created"),
                            )?
                            .ok_or_else(|| wire::rejected(&format!("{path}.created")))?;
                            let body = at(wire::prose(row, "text"), &format!("{path}.text"))?;
                            let author = optional_user(row, "author", &format!("{path}.author"))?
                                .map(|user| match user.name {
                                    Some(name) => name,
                                    None => user.login,
                                });
                            Ok(IssueComment { body, author, created_at_millis })
                        })
                        .collect::<Result<Vec<_>>>()?,
                )
            }
        }
    };
    let custom_fields = if value.get("customFields").is_some() {
        Some(
            optional_list(value, "customFields")?
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    let name =
                        at(wire::text(field, "name"), &format!("customFields[{index}].name"))?;
                    let values = custom_values(
                        optional_value(field, "value"),
                        &format!("customFields[{index}].value"),
                    )?;
                    Ok(IssueCustomField { name, values })
                })
                .collect::<Result<Vec<_>>>()?,
        )
    } else {
        None
    };
    let linked_issues = value.get("links").map(|_| {
        preview
            .linked_issues
            .iter()
            .map(|link| IssueRelation {
                source: IssueSource::YouTrack,
                id: link.issue_id.clone(),
                title: link.summary.clone(),
                relationship: link.link_type.clone(),
                web_url: None,
            })
            .collect()
    });
    Ok(IssueDetails {
        description,
        comments,
        custom_fields,
        linked_issues,
        linked_pull_requests: None,
        partial: false,
    })
}

fn custom_values(value: &Value, path: &str) -> Result<Vec<String>> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(values) if values.len() <= wire::MAX_LIST_ITEMS => values
            .iter()
            .enumerate()
            .map(|(index, item)| custom_values(item, &format!("{path}[{index}]")))
            .collect::<Result<Vec<_>>>()
            .map(|groups| groups.into_iter().flatten().collect()),
        Value::Array(_) => Err(wire::rejected(path)),
        Value::String(raw) if raw.is_empty() => Ok(Vec::new()),
        Value::String(raw) => Ok(vec![at(wire::outgoing_prose(raw, path), path)?]),
        Value::Number(_) | Value::Bool(_) => Ok(vec![value.to_string()]),
        Value::Object(_) => {
            for name in ["name", "fullName", "login", "presentation", "text", "minutes"] {
                if let Some(item) = value.get(name) {
                    return custom_values(item, &format!("{path}.{name}"));
                }
            }
            Ok(vec![at(wire::outgoing_prose(&value.to_string(), path), path)?])
        }
    }
}

fn state_category(
    field: &Value,
    value: &Value,
    path: &str,
    resolved_at_millis: Option<i64>,
) -> Result<TrackerStateCategory> {
    if resolved_at_millis.is_some()
        || at(wire::optional_flag(value, "isResolved"), &format!("{path}.isResolved"))?
            == Some(true)
    {
        return Ok(TrackerStateCategory::Closed);
    }
    if value.is_null() {
        return Ok(TrackerStateCategory::Open);
    }
    let name = at(wire::text(value, "name"), &format!("{path}.name"))?;
    let state_id = at(wire::optional_text(value, "id"), &format!("{path}.id"))?;
    let project_field = at(
        wire::optional_object(field, "projectCustomField"),
        &format!("{path}.projectCustomField"),
    )?;
    let mut is_default = false;
    if let Some(project_field) = project_field {
        for (index, default) in at(
            optional_list(project_field, "defaultValues"),
            &format!("{path}.projectCustomField.defaultValues"),
        )?
        .iter()
        .enumerate()
        {
            let default_id = at(
                wire::text(default, "id"),
                &format!("{path}.projectCustomField.defaultValues[{index}].id"),
            )?;
            is_default |= state_id.as_deref() == Some(default_id.as_str());
        }
    }
    let is_open_name = OPEN_STATE_NAMES.iter().any(|open| name.eq_ignore_ascii_case(open));
    let is_active_name = ACTIVE_STATE_NAMES.iter().any(|active| name.eq_ignore_ascii_case(active));
    Ok(if is_open_name || (is_default && !is_active_name) {
        TrackerStateCategory::Open
    } else {
        TrackerStateCategory::InProgress
    })
}

fn bounded_optional_list<'a>(value: &'a Value, field: &str, limit: usize) -> Result<&'a [Value]> {
    let values = optional_list(value, field)?;
    if values.len() > limit {
        return Err(wire::rejected(field));
    }
    Ok(values)
}

fn description_excerpt(value: &Value) -> Result<Option<String>> {
    let Some(raw) = value.get("description") else { return Ok(None) };
    let Some(raw) = raw.as_str() else {
        return if raw.is_null() { Ok(None) } else { Err(wire::rejected("description")) };
    };
    if raw.len() > MAX_DESCRIPTION_BYTES
        || raw
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(wire::rejected("description"));
    }
    let lines = raw.lines().take(DESCRIPTION_EXCERPT_LINES).collect::<Vec<_>>().join("\n");
    let mut end = lines.len().min(MAX_DESCRIPTION_EXCERPT_BYTES);
    while !lines.is_char_boundary(end) {
        end -= 1;
    }
    let excerpt = lines[..end].trim();
    Ok((!excerpt.is_empty()).then(|| excerpt.to_owned()))
}

fn user(value: &Value, path: &str) -> Result<TrackerAssignee> {
    Ok(TrackerAssignee {
        login: at(wire::text(value, "login"), &format!("{path}.login"))?,
        name: at(wire::optional_text(value, "fullName"), &format!("{path}.fullName"))?,
        avatar: None,
    })
}

fn optional_user(value: &Value, field: &str, path: &str) -> Result<Option<TrackerAssignee>> {
    at(wire::optional_object(value, field), path)?.map(|value| user(value, path)).transpose()
}

fn period_minutes(value: &Value, path: &str) -> Result<Option<u64>> {
    if value.is_null() {
        return Ok(None);
    }
    let minutes = at(wire::count(value, "minutes"), &format!("{path}.minutes"))?;
    if minutes > MAX_PERIOD_MINUTES {
        return Err(wire::rejected(&format!("{path}.minutes")));
    }
    Ok(Some(minutes))
}

fn comment_count(value: &Value) -> Result<Option<u64>> {
    let count = at(wire::optional_count(value, "commentsCount"), "commentsCount")?;
    if count.is_some_and(|count| count > MAX_COMMENT_COUNT) {
        return Err(wire::rejected("commentsCount"));
    }
    Ok(count)
}

fn linked_issues(value: &Value) -> Result<Vec<TrackerLinkedIssue>> {
    let groups = bounded_optional_list(value, "links", MAX_LINK_GROUPS)?;
    let mut issues = Vec::new();
    let mut seen = HashSet::new();
    for (group_index, group) in groups.iter().enumerate() {
        let path = format!("links[{group_index}]");
        let link_type = at(wire::object(group, "linkType"), &format!("{path}.linkType"))?;
        let directed = at(wire::flag(link_type, "directed"), &format!("{path}.linkType.directed"))?;
        let direction = at(wire::text(group, "direction"), &format!("{path}.direction"))?;
        if !matches!(direction.as_str(), "OUTWARD" | "INWARD" | "BOTH") {
            return Err(wire::rejected(&format!("{path}.direction")));
        }
        let name_field =
            if directed && direction == "INWARD" { "targetToSource" } else { "sourceToTarget" };
        let name = at(wire::text(link_type, name_field), &format!("{path}.linkType.{name_field}"))?;
        let members = bounded_optional_list(group, "issues", MAX_LINKED_ISSUES)?;
        for (index, member) in members.iter().enumerate() {
            if issues.len() >= MAX_LINKED_ISSUES {
                return Err(wire::rejected("links"));
            }
            let member_path = format!("{path}.issues[{index}]");
            let issue_id =
                at(wire::text(member, "idReadable"), &format!("{member_path}.idReadable"))?;
            at(validate_issue_id(&issue_id), &format!("{member_path}.idReadable"))?;
            if !seen.insert((name.clone(), issue_id.clone())) {
                return Err(wire::rejected(&format!("{member_path}.idReadable")));
            }
            let mut state = None;
            let mut state_seen = false;
            for (field_index, field) in
                bounded_optional_list(member, "customFields", wire::MAX_LIST_ITEMS)?
                    .iter()
                    .enumerate()
            {
                let field_path = format!("{member_path}.customFields[{field_index}]");
                let field_name = at(wire::text(field, "name"), &format!("{field_path}.name"))?;
                if field_name == STATE {
                    if state_seen {
                        return Err(wire::rejected(&format!("{field_path}.name")));
                    }
                    state_seen = true;
                    state = bundle_field(
                        optional_value(field, "value"),
                        &format!("{field_path}.value"),
                    )?;
                }
            }
            issues.push(TrackerLinkedIssue {
                issue_id,
                summary: at(wire::text(member, "summary"), &format!("{member_path}.summary"))?,
                link_type: name.clone(),
                state,
                resolved_at_millis: at(
                    timestamp(optional_value(member, "resolved")),
                    &format!("{member_path}.resolved"),
                )?,
            });
        }
    }
    Ok(issues)
}

fn subtask_progress(value: &Value) -> Result<Option<TrackerSubtaskProgress>> {
    let Some(subtasks) = at(wire::optional_object(value, "subtasks"), "subtasks")? else {
        return Ok(None);
    };
    let members = bounded_optional_list(subtasks, "issues", MAX_LINKED_ISSUES)?;
    if members.is_empty() {
        return Ok(None);
    }
    let resolved = members.iter().enumerate().try_fold(0_u32, |count, (index, member)| {
        let path = format!("subtasks.issues[{index}]");
        let issue_id = at(wire::text(member, "idReadable"), &format!("{path}.idReadable"))?;
        at(validate_issue_id(&issue_id), &format!("{path}.idReadable"))?;
        let timestamp =
            at(timestamp(optional_value(member, "resolved")), &format!("{path}.resolved"))?;
        Ok::<_, Error>(count + u32::from(timestamp.is_some()))
    })?;
    Ok(Some(TrackerSubtaskProgress { resolved, total: members.len() as u32 }))
}

fn latest_comment(value: &Value, count: Option<u64>) -> Result<Option<TrackerLatestComment>> {
    if count.is_none_or(|count| count > MAX_COMMENTS as u64) {
        return Ok(None);
    }
    let comments = optional_list(value, "comments")?;
    if count != Some(comments.len() as u64) {
        return Ok(None);
    }
    let mut latest = None;
    for (index, comment) in comments.iter().enumerate() {
        let path = format!("comments[{index}]");
        let created_at_millis =
            at(timestamp(optional_value(comment, "created")), &format!("{path}.created"))?
                .ok_or_else(|| wire::rejected(&format!("{path}.created")))?;
        let entry = TrackerLatestComment {
            author: optional_user(comment, "author", &format!("{path}.author"))?,
            created_at_millis,
        };
        if latest.as_ref().is_none_or(|current: &TrackerLatestComment| {
            current.created_at_millis < created_at_millis
        }) {
            latest = Some(entry);
        }
    }
    Ok(latest)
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
