use reqwest::{Response, StatusCode, header::AUTHORIZATION, header::CONTENT_TYPE};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::{NewTrackerIssue, TrackerFieldUpdate, TrackerLinkType};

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
const DURATION_NAME: &str = "duration";
const WORK_TEXT_NAME: &str = "work text";
const JSON_CONTENT_TYPE: &str = "application/json";
const STATE_FIELD: &str = "State";
const PRIORITY_FIELD: &str = "Priority";
const TYPE_FIELD: &str = "Type";
const ASSIGNEE_FIELD: &str = "Assignee";
const MAX_STATE_VALUES: usize = 128;
const PROJECT_CUSTOM_FIELDS_SELECTION: &str = "field(name),bundle(values(name))";
const STATE_VALUES_REJECTED: &str = "state values";
const ISSUE_KEY_SEPARATOR: char = '-';
const STATE_KIND: &str = "StateIssueCustomField";
const ENUM_KIND: &str = "SingleEnumIssueCustomField";
const USER_KIND: &str = "SingleUserIssueCustomField";
const ID_ONLY: &str = "id";
const ISSUE_ID_ONLY: &str = "idReadable";
const WORK_ITEM_FIELDS: &str = "id,duration(minutes)";
const DESCRIPTION_TOO_LARGE: &str = "issue tracker description is too large";
const DURATION_UNITS: [char; 4] = ['w', 'd', 'h', 'm'];
const WRITE_UNREACHABLE: &str = "could not reach issue tracker";
const WRITE_REJECTED: &str = "issue tracker rejected the request";
const WRITE_FAILED: &str = "issue tracker write failed";
const WRITE_RESPONSE_INVALID: &str = "invalid issue tracker write response";
const STATE_NOT_ADMITTED: &str = "issue tracker project does not define this state";
const NOTHING_TO_UPDATE: &str = "no issue field to update";
const EMPTY_COMMENT: &str = "issue tracker comment is empty";
const DURATION_REFUSED: &str = "issue tracker did not accept the duration";
const PROJECT_MISMATCH: &str = "created issue is outside the requested project";
const NOT_FOUND_TABLE: &str = "issue tracker issues";
const NOT_FOUND_DETAIL: &str = "issue or project not found";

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

pub fn parse_state_names(value: &Value) -> Result<Vec<String>> {
    let fields = wire::root_list(value, "customFields")?;
    let state = fields
        .iter()
        .find(|row| {
            wire::object(row, "field")
                .and_then(|field| wire::text(field, "name"))
                .is_ok_and(|name| name == STATE_FIELD)
        })
        .ok_or_else(|| wire::rejected(STATE_VALUES_REJECTED))?;
    let values = wire::list(wire::object(state, "bundle")?, "values")?;
    if values.len() > MAX_STATE_VALUES {
        return Err(wire::rejected(STATE_VALUES_REJECTED));
    }
    values
        .iter()
        .map(|row| {
            let name = wire::text(row, "name")?;
            single_line(&name, MAX_FIELD_VALUE_BYTES, STATE_FIELD)?;
            Ok(name)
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

fn creation_body(issue: &NewTrackerIssue) -> Result<Value> {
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

    pub async fn state_names(&self, issue_id: &str) -> Result<Vec<String>> {
        validate_issue_id(issue_id)?;
        let (project, _) =
            issue_id.split_once(ISSUE_KEY_SEPARATOR).ok_or_else(|| invalid(WRITE_REJECTED))?;
        validate_prefix(project)?;
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url =
            self.connection.endpoint(&format!("api/admin/projects/{project}/customFields"))?;
        let response = self
            .client
            .get(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .query(&[("fields", PROJECT_CUSTOM_FIELDS_SELECTION)])
            .send()
            .await
            .map_err(|_| failure(WRITE_UNREACHABLE))?;
        let body = read_body(self.checked(response)?)
            .await
            .map_err(|_| failure(WRITE_RESPONSE_INVALID))?;
        parse_state_names(&body)
    }

    pub async fn transition_issue(&self, issue_id: &str, state: &str) -> Result<()> {
        let admitted = self.state_names(issue_id).await?;
        if !admitted.iter().any(|name| name == state) {
            return Err(invalid(STATE_NOT_ADMITTED));
        }
        self.update_issue_fields(
            issue_id,
            &TrackerFieldUpdate { state: Some(state.to_owned()), ..TrackerFieldUpdate::default() },
        )
        .await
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
        let response = self.post("api/issues", ISSUE_ID_ONLY, &body).await?;
        let value = read_body(response).await.map_err(|_| failure(WRITE_RESPONSE_INVALID))?;
        let issue_id = wire::text(&value, ISSUE_ID_ONLY)?;
        validate_issue_id(&issue_id)?;
        if !issue_id.starts_with(&format!("{}-", issue.project_key)) {
            return Err(failure(PROJECT_MISMATCH));
        }
        Ok(issue_id)
    }

    async fn post(&self, path: &str, fields: &str, body: &Value) -> Result<Response> {
        let _permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let url = self.connection.endpoint(path)?;
        let payload = serde_json::to_vec(body).map_err(|_| invalid(WRITE_REJECTED))?;
        let response = self
            .client
            .post(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .header(CONTENT_TYPE, JSON_CONTENT_TYPE)
            .query(&[("fields", fields)])
            .body(payload)
            .send()
            .await
            .map_err(|_| failure(WRITE_UNREACHABLE))?;
        self.checked(response)
    }

    fn checked(&self, response: Response) -> Result<Response> {
        match response.status() {
            status if status.is_success() => Ok(response),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                Err(Error::Authentication { host: self.connection.host()?, username: None })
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
