use reqwest::Url;
use serde_json::Value;
use shared_errors::Result;
use shared_types::provider::{ProviderIssue, ProviderRequestState};

use crate::contract::identity::{ProviderInstance, ProviderKind, RepositoryLocator};
use crate::contract::time::Timestamp;
use crate::wire;

const MIN_ISSUE_NUMBER: u64 = 1;
const GITHUB_ISSUE_PATH: &str = "issues";
const GITHUB_PULL_REQUEST_MARKER: &str = "pull_request";
const GITLAB_ISSUE_SEPARATOR: &str = "-";
const ISSUE_OPEN: &str = "open";
const ISSUE_OPENED: &str = "opened";
const ISSUE_CLOSED: &str = "closed";
const MILLISECONDS_PER_SECOND: i64 = 1_000;

pub fn issue_browser_url(
    instance: &ProviderInstance,
    locator: &RepositoryLocator,
    number: u64,
) -> Result<String> {
    if number < MIN_ISSUE_NUMBER {
        return Err(wire::rejected("issue number"));
    }
    let mut segments: Vec<&str> = locator.namespace().iter().map(String::as_str).collect();
    segments.push(locator.name());
    if instance.kind() == ProviderKind::GitLab {
        segments.push(GITLAB_ISSUE_SEPARATOR);
    } else {
        locator.require_flat()?;
    }
    segments.push(GITHUB_ISSUE_PATH);
    let number = number.to_string();
    segments.push(&number);
    Ok(instance.web_origin().resolve(&segments, &[])?.to_string())
}

pub fn github_issue(
    value: &Value,
    instance: &ProviderInstance,
    locator: &RepositoryLocator,
) -> Result<Option<ProviderIssue>> {
    match value.get(GITHUB_PULL_REQUEST_MARKER) {
        Some(marker) if marker.is_object() => return Ok(None),
        Some(_) => return Err(wire::rejected(GITHUB_PULL_REQUEST_MARKER)),
        None => {}
    }
    issue(value, instance, locator, "number", "user", "login", "html_url").map(Some)
}

pub fn gitlab_issue(
    value: &Value,
    instance: &ProviderInstance,
    locator: &RepositoryLocator,
) -> Result<ProviderIssue> {
    issue(value, instance, locator, "iid", "author", "username", "web_url")
}

fn issue(
    value: &Value,
    instance: &ProviderInstance,
    locator: &RepositoryLocator,
    number_field: &str,
    author_field: &str,
    login_field: &str,
    url_field: &str,
) -> Result<ProviderIssue> {
    let number = wire::count(value, number_field)?;
    let web_url = issue_browser_url(instance, locator, number)?;
    let raw_url = wire::text(value, url_field)?;
    let url = Url::parse(&raw_url).map_err(|_| wire::rejected(url_field))?;
    if instance.web_origin().accept(&url)?.as_str() != web_url.as_str() {
        return Err(wire::rejected(url_field));
    }
    let assignee_field = if instance.kind() == ProviderKind::GitHub { "login" } else { "username" };
    let assignees = match value.get("assignees") {
        Some(_) => wire::list(value, "assignees")?
            .iter()
            .map(|person| wire::text(person, assignee_field))
            .collect::<Result<Vec<_>>>()?,
        None => wire::optional_object(value, "assignee")?
            .map(|person| wire::text(person, assignee_field))
            .transpose()?
            .into_iter()
            .collect(),
    };
    let assignee = assignees.first().cloned();
    let labels = match value.get("labels") {
        None => Vec::new(),
        Some(_) if instance.kind() == ProviderKind::GitHub => wire::list(value, "labels")?
            .iter()
            .map(|label| wire::text(label, "name"))
            .collect::<Result<Vec<_>>>()?,
        Some(_) => wire::list(value, "labels")?
            .iter()
            .map(|label| {
                label
                    .as_str()
                    .ok_or_else(|| wire::rejected("labels"))
                    .and_then(|name| wire::bounded_text(name, "labels"))
            })
            .collect::<Result<Vec<_>>>()?,
    };
    let state = match (instance.kind(), wire::text(value, "state")?.as_str()) {
        (ProviderKind::GitHub, ISSUE_OPEN) | (ProviderKind::GitLab, ISSUE_OPENED) => {
            ProviderRequestState::Open
        }
        (_, ISSUE_CLOSED) => ProviderRequestState::Closed,
        _ => return Err(wire::rejected("state")),
    };
    let description_field =
        if instance.kind() == ProviderKind::GitHub { "body" } else { "description" };
    let comment_field =
        if instance.kind() == ProviderKind::GitHub { "comments" } else { "user_notes_count" };
    let description = wire::prose(value, description_field)?;
    Ok(ProviderIssue {
        number,
        id: number.to_string(),
        title: wire::text(value, "title")?,
        author: wire::text(wire::object(value, author_field)?, login_field)?,
        state,
        assignee,
        assignees,
        labels,
        source: instance.kind(),
        web_url,
        updated_at_millis: Timestamp::optional_from_field(value, "updated_at")?
            .map(|timestamp| timestamp.epoch_seconds() * MILLISECONDS_PER_SECOND),
        description: (!description.is_empty()).then_some(description),
        comment_count: wire::optional_count(value, comment_field)?,
    })
}
