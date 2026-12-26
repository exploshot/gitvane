use reqwest::Url;
use serde_json::Value;
use shared_errors::{DispatchPhase, Error, Result};
use shared_types::provider::{ProviderIssue, ProviderIssueTransition, ProviderRequestState};
use shared_types::{IssueComment, IssueDetails, IssueRelation, IssueSource};

use crate::contract::dto::{UNCERTAIN_WRITE, WriteOutcome};
use crate::contract::identity::{ProviderInstance, ProviderKind, RepositoryLocator};
use crate::contract::time::Timestamp;
use crate::transport::{ApiClient, pagination::PageCursor};
use crate::wire;

const MIN_ISSUE_NUMBER: u64 = 1;
const GITHUB_ISSUE_PATH: &str = "issues";
const GITHUB_PULL_REQUEST_MARKER: &str = "pull_request";
const GITLAB_ISSUE_SEPARATOR: &str = "-";
const ISSUE_OPEN: &str = "open";
const ISSUE_OPENED: &str = "opened";
const ISSUE_CLOSED: &str = "closed";
pub(crate) const MILLISECONDS_PER_SECOND: i64 = 1_000;
const GITHUB_CROSS_REFERENCE: &str = "cross-referenced";
const GITHUB_REFERENCE_TYPE: &str = "issue";
const GITLAB_RELATES_TO: &str = "relates_to";
const GITLAB_RELATED_MERGE_REQUEST: &str = "related_merge_request";
const MAX_ISSUE_DETAIL_PAGES: usize = 20;

type CommentParser = fn(&Value) -> Result<Option<IssueComment>>;

pub struct IssueRows {
    pub items: Vec<Value>,
    pub complete: bool,
}

pub type IssueReport = dyn Fn(ProviderIssue) -> Result<()> + Send + Sync;
pub(crate) type RowsReport<'a> = dyn Fn(&[Value]) -> Result<()> + Send + Sync + 'a;

pub(crate) async fn post_issue_comment(
    client: &ApiClient,
    mut path: Vec<String>,
    number: String,
    endpoint: &str,
    body: String,
) -> Result<WriteOutcome<Value>> {
    path.extend([GITHUB_ISSUE_PATH.to_owned(), number, endpoint.to_owned()]);
    client.post(&crate::github::borrow_path(&path), serde_json::json!({ "body": body })).await
}

pub async fn issue_rows(client: &ApiClient, path: &[&str]) -> Result<IssueRows> {
    issue_rows_reporting(client, path, &|_| Ok(())).await
}

pub(crate) async fn issue_rows_reporting(
    client: &ApiClient,
    path: &[&str],
    report: &RowsReport<'_>,
) -> Result<IssueRows> {
    let query = client.page_query();
    let mut cursor = PageCursor::First;
    let mut items = Vec::new();
    for _ in 0..MAX_ISSUE_DETAIL_PAGES {
        let page = client.detail_page(path, &query, cursor).await?;
        let next = page.cursor();
        items.extend(page.items);
        match next {
            Some(next) => {
                report(&items)?;
                cursor = next;
            }
            None => return Ok(IssueRows { items, complete: true }),
        }
    }
    Ok(IssueRows { items, complete: false })
}

pub(crate) async fn comment_rows(
    client: &ApiClient,
    path: &[&str],
    report: &RowsReport<'_>,
) -> Result<IssueRows> {
    match client.scope().instance().kind() {
        ProviderKind::Forgejo => {
            let items = wire::root_list(&client.get(path).await?, "comments")?.clone();
            Ok(IssueRows { items, complete: true })
        }
        ProviderKind::GitHub | ProviderKind::GitLab => {
            issue_rows_reporting(client, path, report).await
        }
    }
}

pub fn attach_details(
    issue: &mut ProviderIssue,
    comments: Vec<IssueComment>,
    linked_issues: Vec<IssueRelation>,
    linked_pull_requests: Vec<IssueRelation>,
    complete: bool,
) {
    issue.details = Some(IssueDetails {
        jira: None,
        description: issue.description.clone(),
        partial: !complete
            || issue.comment_count.is_some_and(|count| count != comments.len() as u64),
        comments: Some(comments),
        linked_issues: Some(linked_issues),
        linked_pull_requests: Some(linked_pull_requests),
    });
}

pub(crate) fn report_comments(
    issue: &ProviderIssue,
    rows: &[Value],
    parse: CommentParser,
    report: &IssueReport,
) -> Result<()> {
    let mut shown = issue.clone();
    shown.details = Some(IssueDetails {
        jira: None,
        description: issue.description.clone(),
        partial: true,
        comments: Some(comments_of(rows, parse)?),
        linked_issues: None,
        linked_pull_requests: None,
    });
    report(shown)
}

pub(crate) fn comments_of(rows: &[Value], parse: CommentParser) -> Result<Vec<IssueComment>> {
    let mut comments =
        rows.iter().filter_map(|row| parse(row).transpose()).collect::<Result<Vec<_>>>()?;
    comments.sort_by_key(|comment| comment.created_at_millis);
    Ok(comments)
}

pub fn github_comment(value: &Value) -> Result<Option<IssueComment>> {
    comment(value, "user", "login", "body", "created_at").map(Some)
}

pub fn gitlab_comment(value: &Value) -> Result<Option<IssueComment>> {
    if wire::optional_flag(value, "system")? == Some(true) {
        return Ok(None);
    }
    comment(value, "author", "username", "body", "created_at").map(Some)
}

fn comment(
    value: &Value,
    author_field: &str,
    login_field: &str,
    body_field: &str,
    time_field: &str,
) -> Result<IssueComment> {
    if wire::present(value, body_field)?.is_null() {
        return Err(wire::rejected(body_field));
    }
    let author = wire::optional_object(value, author_field)?
        .map(|person| wire::text(person, login_field))
        .transpose()?;
    let timestamp = Timestamp::parse(&wire::text(value, time_field)?, time_field)?;
    Ok(IssueComment {
        body: wire::prose(value, body_field)?,
        author,
        created_at_millis: timestamp.epoch_seconds() * MILLISECONDS_PER_SECOND,
    })
}

pub fn linked_reference(
    value: &Value,
    instance: &ProviderInstance,
) -> Result<Option<(IssueRelation, bool)>> {
    if instance.kind() == ProviderKind::Forgejo {
        return crate::forgejo::linked_reference(value, instance);
    }
    match github_reference(value, instance)? {
        Some(relation) => Ok(Some((relation, github_reference_is_pull(value)?))),
        None => Ok(None),
    }
}

pub fn github_reference(
    value: &Value,
    instance: &ProviderInstance,
) -> Result<Option<IssueRelation>> {
    if wire::text(value, "event")? != GITHUB_CROSS_REFERENCE {
        return Ok(None);
    }
    let source = wire::object(value, "source")?;
    if wire::text(source, "type")? != GITHUB_REFERENCE_TYPE {
        return Ok(None);
    }
    referenced_issue(wire::object(source, "issue")?, instance, GITHUB_CROSS_REFERENCE).map(Some)
}

pub(crate) fn referenced_issue(
    issue: &Value,
    instance: &ProviderInstance,
    relationship: &str,
) -> Result<IssueRelation> {
    if wire::count(issue, "number")? < MIN_ISSUE_NUMBER {
        return Err(wire::rejected("number"));
    }
    let raw_url = wire::text(issue, "html_url")?;
    let url = Url::parse(&raw_url).map_err(|_| wire::rejected("html_url"))?;
    instance.web_origin().accept(&url)?;
    Ok(IssueRelation {
        source: IssueSource::from(instance.kind()),
        id: raw_url.clone(),
        title: wire::text(issue, "title")?,
        relationship: relationship.to_owned(),
        web_url: Some(raw_url),
    })
}

pub fn github_reference_is_pull(value: &Value) -> Result<bool> {
    let source = wire::object(value, "source")?;
    let issue = wire::object(source, "issue")?;
    match issue.get("pull_request") {
        None => Ok(false),
        Some(marker) if marker.is_object() => Ok(true),
        Some(_) => Err(wire::rejected("pull_request")),
    }
}

pub fn gitlab_relation(
    value: &Value,
    instance: &ProviderInstance,
    is_pull: bool,
) -> Result<IssueRelation> {
    if wire::count(value, "iid")? < MIN_ISSUE_NUMBER {
        return Err(wire::rejected("iid"));
    }
    let raw_url = wire::text(value, "web_url")?;
    let url = Url::parse(&raw_url).map_err(|_| wire::rejected("web_url"))?;
    instance.web_origin().accept(&url)?;
    let reference = match wire::optional_object(value, "references")? {
        Some(references) => wire::text(references, "full")?,
        None => raw_url.clone(),
    };
    let relationship = if is_pull {
        GITLAB_RELATED_MERGE_REQUEST.to_owned()
    } else {
        match wire::optional_text(value, "link_type")? {
            Some(value) => value,
            None => GITLAB_RELATES_TO.to_owned(),
        }
    };
    Ok(IssueRelation {
        source: IssueSource::GitLab,
        id: reference,
        title: wire::text(value, "title")?,
        relationship,
        web_url: Some(raw_url),
    })
}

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
        Some(Value::Null) if instance.kind() == ProviderKind::Forgejo => {}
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

pub(crate) fn checked_issue_url(
    instance: &ProviderInstance,
    locator: &RepositoryLocator,
    number: u64,
    raw_url: &str,
    url_field: &str,
) -> Result<String> {
    let web_url = issue_browser_url(instance, locator, number)?;
    let url = Url::parse(raw_url).map_err(|_| wire::rejected(url_field))?;
    if instance.web_origin().accept(&url)?.as_str() != web_url.as_str() {
        return Err(wire::rejected(url_field));
    }
    Ok(web_url)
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
    let raw_url = wire::text(value, url_field)?;
    let web_url = checked_issue_url(instance, locator, number, &raw_url, url_field)?;
    let github_shaped = instance.kind() != ProviderKind::GitLab;
    let assignee_field = if github_shaped { "login" } else { "username" };
    let assignees = match value.get("assignees").filter(|assignees| !assignees.is_null()) {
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
        Some(_) if github_shaped => wire::list(value, "labels")?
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
        (ProviderKind::GitHub | ProviderKind::Forgejo, ISSUE_OPEN)
        | (ProviderKind::GitLab, ISSUE_OPENED) => ProviderRequestState::Open,
        (_, ISSUE_CLOSED) => ProviderRequestState::Closed,
        _ => return Err(wire::rejected("state")),
    };
    let description_field = if github_shaped { "body" } else { "description" };
    let comment_field = if github_shaped { "comments" } else { "user_notes_count" };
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
        more_assignees: false,
        more_labels: false,
        source: instance.kind(),
        web_url,
        updated_at_millis: Timestamp::optional_from_field(value, "updated_at")?
            .map(|timestamp| timestamp.epoch_seconds() * MILLISECONDS_PER_SECOND),
        description: (!description.is_empty()).then_some(description),
        comment_count: wire::optional_count(value, comment_field)?,
        details: None,
    })
}

pub(crate) fn settled_transition(
    outcome: WriteOutcome<Value>,
    parse: impl FnOnce(&Value) -> Result<ProviderIssue>,
    number: u64,
    transition: ProviderIssueTransition,
    provider: ProviderKind,
) -> Result<ProviderIssue> {
    let post_send = |error: Error| error.with_dispatch_phase(DispatchPhase::PostSend);
    let (written, _fault) = outcome.into_parts::<ProviderIssue>().map_err(|_| {
        post_send(Error::Provider {
            provider: provider.label().to_owned(),
            detail: UNCERTAIN_WRITE.to_owned(),
        })
    })?;
    let issue = parse(&written).map_err(post_send)?;
    if issue.number != number {
        return Err(post_send(wire::rejected("issue number")));
    }
    if issue.state != transition.resulting_state() {
        return Err(post_send(wire::rejected("issue state")));
    }
    Ok(issue)
}
