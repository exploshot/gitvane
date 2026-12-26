use reqwest::{Response, StatusCode, header::AUTHORIZATION, header::CONTENT_TYPE};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::text_safety::is_bidi_control;
use shared_types::{IssueTransition, NewTrackerIssue, TrackerFieldUpdate, TrackerLinkType};

use super::{
    REQUEST_CAPACITY_UNAVAILABLE, REQUEST_LIMIT, TrackerClient, failure, read_body,
    validate_issue_id, validate_prefix,
};
use crate::issue_retry_after;
use crate::wire::{self, invalid};

pub const MAX_COMMENT_BYTES: usize = 4000;
pub const MAX_WRITE_DESCRIPTION_BYTES: usize = 65_536;
const MAX_SUMMARY_BYTES: usize = 256;
const MAX_FIELD_VALUE_BYTES: usize = 128;
const MAX_DURATION_BYTES: usize = 64;
const MAX_WORK_TEXT_BYTES: usize = 1024;
const SUMMARY_NAME: &str = "summary";
const FIELD_NAME: &str = "field name";
const DURATION_NAME: &str = "duration";
const WORK_TEXT_NAME: &str = "work text";
const JSON_CONTENT_TYPE: &str = "application/json";
const STATE_FIELD: &str = "State";
const PRIORITY_FIELD: &str = "Priority";
const TYPE_FIELD: &str = "Type";
const ASSIGNEE_FIELD: &str = "Assignee";
const MAX_STATE_VALUES: usize = 128;
const EVENT_STATE_SEPARATOR: char = '@';
const STATE_SELECTION: &str = "customFields(name,$type,possibleEvents(id,presentation),value(name),\
projectCustomField(bundle(values(name))))";
const TEXT_KIND: &str = "TextIssueCustomField";
const STATE_MACHINE_KIND: &str = "StateMachineIssueCustomField";
const EVENT_KIND: &str = "Event";
const TRACKER_NAME: &str = "YouTrack";
const MAX_REFUSAL_CHARS: usize = 500;
const STATE_VALUES_REJECTED: &str = "state values";
const STATE_KIND: &str = "StateIssueCustomField";
const ENUM_KIND: &str = "SingleEnumIssueCustomField";
const USER_KIND: &str = "SingleUserIssueCustomField";
const ID_ONLY: &str = "id";
const ISSUE_ID_ONLY: &str = "idReadable";
const WORK_ITEM_FIELDS: &str = "id,duration(minutes)";
const DESCRIPTION_TOO_LARGE: &str = "issue tracker description is too large";
const DURATION_UNITS: [char; 4] = ['w', 'd', 'h', 'm'];
const WRITE_UNREACHABLE: &str = "could not reach issue tracker";
pub const WRITE_REJECTED: &str = "issue tracker rejected the request";
const WRITE_FAILED: &str = "issue tracker write failed";
const WRITE_RESPONSE_INVALID: &str = "invalid issue tracker write response";
pub const STATE_NOT_ADMITTED: &str = "issue tracker project does not define this state";
const NOTHING_TO_UPDATE: &str = "no issue field to update";
const EMPTY_COMMENT: &str = "issue tracker comment is empty";
const DURATION_REFUSED: &str = "issue tracker did not accept the duration";
const PROJECT_MISMATCH: &str = "created issue is outside the requested project";
const NOT_FOUND_TABLE: &str = "issue tracker issues";
const NOT_FOUND_DETAIL: &str = "issue or project not found";
const REQUIRED_ERROR: &str = "Field required";
const REQUIRED_WORKFLOW: &str = "require";
const SAMPLE_SELECTION: &str = "customFields(name,$type,projectCustomField(bundle(values(name))))";
const MAX_OFFERED_VALUES: usize = 20;

pub fn validate_comment(body: &str) -> Result<()> {
    if body.trim().is_empty() {
        return Err(invalid(EMPTY_COMMENT));
    }
    if body.len() > MAX_COMMENT_BYTES {
        return Err(Error::TrackerCommentTooLarge { bytes: body.len(), limit: MAX_COMMENT_BYTES });
    }
    Ok(())
}

fn validate_duration(duration: &str) -> Result<()> {
    let mut tokens = 0usize;
    for token in duration.split_whitespace() {
        let digits = token.trim_end_matches(DURATION_UNITS);
        let unit = &token[digits.len()..];
        let valid = unit.chars().count() == 1
            && !digits.is_empty()
            && digits.bytes().all(|byte| byte.is_ascii_digit())
            && digits.bytes().any(|byte| byte != b'0');
        if !valid {
            return Err(invalid(DURATION_REFUSED));
        }
        tokens += 1;
    }
    if tokens == 0 {
        return Err(invalid(DURATION_REFUSED));
    }
    Ok(())
}

fn single_line<'a>(value: &'a str, limit: usize, name: &str) -> Result<&'a str> {
    if value.trim().is_empty() || value.len() > limit || value.chars().any(char::is_control) {
        return Err(invalid(&format!("invalid issue tracker {name}")));
    }
    Ok(value)
}

pub fn parse_state_options(issue: &Value) -> Result<Vec<(IssueTransition, bool)>> {
    let mut state = None;
    for row in wire::list(issue, "customFields")? {
        if wire::text(row, "name")? == STATE_FIELD {
            state = Some(row);
            break;
        }
    }
    let state = state.ok_or_else(|| wire::rejected(STATE_VALUES_REJECTED))?;
    let event = wire::text(state, "$type")? == STATE_MACHINE_KIND;
    let (values, label) = if event {
        (wire::list(state, "possibleEvents")?, "presentation")
    } else {
        let bundle = wire::object(wire::object(state, "projectCustomField")?, "bundle")?;
        (wire::list(bundle, "values")?, "name")
    };
    if values.len() > MAX_STATE_VALUES {
        return Err(wire::rejected(STATE_VALUES_REJECTED));
    }
    let current =
        if event { wire::text(wire::object(state, "value")?, "name")? } else { String::new() };
    values
        .iter()
        .map(|row| {
            let name = wire::text(row, label)?;
            single_line(&name, MAX_FIELD_VALUE_BYTES, STATE_FIELD)?;
            let id = if event {
                format!("{}{EVENT_STATE_SEPARATOR}{current}", wire::text(row, "id")?)
            } else {
                name.clone()
            };
            Ok((IssueTransition { id, name }, event))
        })
        .collect()
}

fn named_field(name: &str, kind: &str, value: &str) -> Result<Value> {
    let value = single_line(value, MAX_FIELD_VALUE_BYTES, name)?;
    Ok(json!({ "name": name, "$type": kind, "value": { "name": value } }))
}

fn assignee_field(login: &str) -> Result<Value> {
    let login = single_line(login, MAX_FIELD_VALUE_BYTES, ASSIGNEE_FIELD)?;
    Ok(json!({ "name": ASSIGNEE_FIELD, "$type": USER_KIND, "value": { "login": login } }))
}

fn update_fields(update: &TrackerFieldUpdate) -> Result<Vec<Value>> {
    let mut fields = Vec::new();
    if let Some(state) = &update.state {
        fields.push(named_field(STATE_FIELD, STATE_KIND, state)?);
    }
    if let Some(priority) = &update.priority {
        fields.push(named_field(PRIORITY_FIELD, ENUM_KIND, priority)?);
    }
    if let Some(assignee) = &update.assignee {
        fields.push(assignee_field(assignee)?);
    }
    Ok(fields)
}

pub fn creation_body(issue: &NewTrackerIssue) -> Result<Value> {
    validate_prefix(&issue.project_key)?;
    let summary = single_line(&issue.summary, MAX_SUMMARY_BYTES, SUMMARY_NAME)?;
    let mut fields = Vec::new();
    if let Some(priority) = &issue.priority {
        fields.push(named_field(PRIORITY_FIELD, ENUM_KIND, priority)?);
    }
    if let Some(issue_type) = &issue.issue_type {
        fields.push(named_field(TYPE_FIELD, ENUM_KIND, issue_type)?);
    }
    if let Some(assignee) = &issue.assignee {
        fields.push(assignee_field(assignee)?);
    }
    for (name, value) in &issue.list_fields {
        fields.push(named_field(name, ENUM_KIND, value)?);
    }
    for (name, value) in &issue.text_fields {
        let name = single_line(name, MAX_FIELD_VALUE_BYTES, FIELD_NAME)?;
        fields.push(json!({ "name": name, "$type": TEXT_KIND, "value": { "text": value } }));
    }
    let mut body = json!({
        "project": { "shortName": issue.project_key },
        "summary": summary,
        "customFields": fields,
    });
    if let Some(description) = &issue.description {
        if description.len() > MAX_WRITE_DESCRIPTION_BYTES {
            return Err(invalid(DESCRIPTION_TOO_LARGE));
        }
        body["description"] = Value::String(description.clone());
    }
    Ok(body)
}

impl TrackerClient {
    pub async fn add_comment(&self, issue_id: &str, body: &str) -> Result<()> {
        validate_issue_id(issue_id)?;
        validate_comment(body)?;
        self.post(&format!("api/issues/{issue_id}/comments"), ID_ONLY, &json!({ "text": body }))
            .await?;
        Ok(())
    }

    pub async fn state_options(&self, issue_id: &str) -> Result<Vec<(IssueTransition, bool)>> {
        validate_issue_id(issue_id)?;
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint(&format!("api/issues/{issue_id}"))?;
        let response = self
            .client
            .get(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .query(&[("fields", STATE_SELECTION)])
            .send()
            .await
            .map_err(|_| failure(WRITE_UNREACHABLE))?;
        let body = read_body(self.checked(response)?)
            .await
            .map_err(|_| failure(WRITE_RESPONSE_INVALID))?;
        parse_state_options(&body)
    }

    pub async fn transition_issue(&self, issue_id: &str, id: &str) -> Result<()> {
        let offered = self.state_options(issue_id).await?;
        let Some((option, event)) = offered.into_iter().find(|(option, _)| option.id == id) else {
            return Err(invalid(STATE_NOT_ADMITTED));
        };
        let Some((event_id, _)) = option.id.split_once(EVENT_STATE_SEPARATOR).filter(|_| event)
        else {
            let update =
                TrackerFieldUpdate { state: Some(option.name), ..TrackerFieldUpdate::default() };
            return self.update_issue_fields(issue_id, &update).await;
        };
        let field = json!({
            "name": STATE_FIELD,
            "$type": STATE_MACHINE_KIND,
            "event": { "id": event_id, "$type": EVENT_KIND },
        });
        let body = json!({ "customFields": [field] });
        self.post(&format!("api/issues/{issue_id}"), ISSUE_ID_ONLY, &body).await?;
        Ok(())
    }

    pub async fn update_issue_fields(
        &self,
        issue_id: &str,
        update: &TrackerFieldUpdate,
    ) -> Result<()> {
        validate_issue_id(issue_id)?;
        let fields = update_fields(update)?;
        if fields.is_empty() {
            return Err(invalid(NOTHING_TO_UPDATE));
        }
        self.post(
            &format!("api/issues/{issue_id}"),
            ISSUE_ID_ONLY,
            &json!({ "customFields": fields }),
        )
        .await?;
        Ok(())
    }

    pub async fn log_work(&self, issue_id: &str, duration: &str, text: Option<&str>) -> Result<()> {
        validate_issue_id(issue_id)?;
        let duration = single_line(duration, MAX_DURATION_BYTES, DURATION_NAME)?;
        validate_duration(duration)?;
        let mut body = json!({ "duration": { "presentation": duration } });
        if let Some(text) = text {
            body["text"] =
                Value::String(single_line(text, MAX_WORK_TEXT_BYTES, WORK_TEXT_NAME)?.to_owned());
        }
        self.post(
            &format!("api/issues/{issue_id}/timeTracking/workItems"),
            WORK_ITEM_FIELDS,
            &body,
        )
        .await?;
        Ok(())
    }

    pub async fn link_issues(
        &self,
        issue_id: &str,
        link: TrackerLinkType,
        target: &str,
    ) -> Result<()> {
        validate_issue_id(issue_id)?;
        validate_issue_id(target)?;
        let body = json!({
            "query": format!("{} {target}", link.command()),
            "issues": [{ "idReadable": issue_id }],
        });
        self.post("api/commands", ID_ONLY, &body).await?;
        Ok(())
    }

    pub async fn create_issue(&self, issue: &NewTrackerIssue) -> Result<String> {
        let body = creation_body(issue)?;
        let response = self.send("api/issues", ISSUE_ID_ONLY, &body).await?;
        if response.status() == StatusCode::BAD_REQUEST {
            return Err(self.creation_refusal(&issue.project_key, response).await);
        }
        let response = self.checked(response)?;
        let value = read_body(response).await.map_err(|_| failure(WRITE_RESPONSE_INVALID))?;
        let issue_id = wire::text(&value, ISSUE_ID_ONLY)?;
        validate_issue_id(&issue_id)?;
        if !issue_id.starts_with(&format!("{}-", issue.project_key)) {
            return Err(failure(PROJECT_MISMATCH));
        }
        Ok(issue_id)
    }

    async fn creation_refusal(&self, project_key: &str, response: Response) -> Error {
        let Ok(refused) = read_body(response).await else {
            return invalid(WRITE_REJECTED);
        };
        if required_field(&refused).is_none() {
            return refusal(&refused);
        }
        let sample = self.sample_fields(project_key).await;
        match required_field_prompt(&refused, sample.as_ref()) {
            Some(prompt) => invalid(&prompt),
            None => refusal(&refused),
        }
    }

    async fn sample_fields(&self, project_key: &str) -> Result<Value> {
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint("api/issues")?;
        let query = format!("project: {project_key}");
        let response = self
            .client
            .get(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .query(&[("fields", SAMPLE_SELECTION), ("query", query.as_str()), ("$top", "1")])
            .send()
            .await
            .map_err(|_| failure(WRITE_UNREACHABLE))?;
        read_body(self.checked(response)?).await.map_err(|_| failure(WRITE_RESPONSE_INVALID))
    }

    async fn post(&self, path: &str, fields: &str, body: &Value) -> Result<Response> {
        let response = self.send(path, fields, body).await?;
        if response.status() == StatusCode::BAD_REQUEST {
            return Err(match read_body(response).await {
                Ok(body) => refusal(&body),
                Err(_) => invalid(WRITE_REJECTED),
            });
        }
        self.checked(response)
    }

    async fn send(&self, path: &str, fields: &str, body: &Value) -> Result<Response> {
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint(path)?;
        let payload = serde_json::to_vec(body).map_err(|_| invalid(WRITE_REJECTED))?;
        self.client
            .post(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .header(CONTENT_TYPE, JSON_CONTENT_TYPE)
            .query(&[("fields", fields)])
            .body(payload)
            .send()
            .await
            .map_err(|_| failure(WRITE_UNREACHABLE))
    }

    fn checked(&self, response: Response) -> Result<Response> {
        match response.status() {
            status if status.is_success() => Ok(response),
            StatusCode::UNAUTHORIZED => {
                Err(Error::Authentication { host: self.connection.host()?, username: None })
            }
            StatusCode::FORBIDDEN => {
                Err(Error::ProviderPermissionDenied { provider: TRACKER_NAME.to_owned() })
            }
            StatusCode::NOT_FOUND => Err(Error::RecordNotFound {
                table: NOT_FOUND_TABLE,
                detail: NOT_FOUND_DETAIL.to_owned(),
            }),
            StatusCode::BAD_REQUEST => Err(invalid(WRITE_REJECTED)),
            StatusCode::TOO_MANY_REQUESTS => Err(Error::YouTrackRateLimited {
                retry_after_seconds: issue_retry_after::cooldown(response.headers()),
            }),
            _ => Err(failure(WRITE_FAILED)),
        }
    }
}

fn shown(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !is_bidi_control(*c))
        .take(MAX_REFUSAL_CHARS)
        .collect()
}

fn refusal(body: &Value) -> Error {
    let words = ["error_description", "error"]
        .into_iter()
        .find_map(|key| body.get(key).and_then(Value::as_str))
        .map(shown);
    match words {
        Some(words) if !words.is_empty() => invalid(&format!("{WRITE_REJECTED}: {words}")),
        _ => invalid(WRITE_REJECTED),
    }
}

fn required_field(refused: &Value) -> Option<&str> {
    let said = |key: &str, value: &str| refused.get(key).and_then(Value::as_str) == Some(value);
    let required = said("error", REQUIRED_ERROR) || said("error_workflow_type", REQUIRED_WORKFLOW);
    refused.get("error_field").and_then(Value::as_str).filter(|_| required)
}

pub fn required_field_prompt(
    refused: &Value,
    sample: std::result::Result<&Value, &Error>,
) -> Option<String> {
    let name = required_field(refused)?;
    let field = sample
        .ok()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|issue| issue.get("customFields").and_then(Value::as_array))
        .flatten()
        .find(|field| field.get("name").and_then(Value::as_str) == Some(name));
    let text =
        field.and_then(|field| field.get("$type")).and_then(Value::as_str) == Some(TEXT_KIND);
    let option = if text { "--text-field" } else { "--field" };
    let values: Vec<String> = field
        .and_then(|field| field.pointer("/projectCustomField/bundle/values"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| value.get("name").and_then(Value::as_str))
        .take(MAX_OFFERED_VALUES)
        .map(shown)
        .collect();
    let name = shown(name);
    let quoted = name.replace('\'', "'\\''");
    let mut prompt = format!(
        "{TRACKER_NAME} requires the field '{name}' for this issue; add {option} '{quoted}=VALUE'"
    );
    if !values.is_empty() {
        prompt.push_str(" with one of: ");
        prompt.push_str(&values.join(", "));
    }
    Some(prompt)
}
