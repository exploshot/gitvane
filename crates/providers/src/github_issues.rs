use std::collections::BTreeSet;

use reqwest::{StatusCode, Url};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderIssue, ProviderIssueState, ProviderRequestState};

use crate::contract::identity::{
    ProviderInstance, RemoteRepositoryId, RepositoryIdentity, RepositoryLocator,
};
use crate::contract::time::Timestamp;
use crate::github::{GHOST_LOGIN, GithubAdapter};
use crate::github_graphql::{RepositoryIssues, repository_issues as issues};
use crate::provider_issues::{MILLISECONDS_PER_SECOND, checked_issue_url};
use crate::transport::diagnostics::ConnectionFailure;
use crate::transport::pagination::{DEFAULT_PAGE_SIZE, PAGE_PARAMETER, Page, PageCursor};
use crate::transport::{MAX_PROVIDER_CURSOR_TOKEN_BYTES, PROVIDER_CURSOR_PARAMETER};
use crate::wire;

const MORE_NOT_SHOWN: &str = "more not shown";
const CURSOR_REPOSITORY_PARAMETER: &str = "repository";
const CURSOR_STATE_PARAMETER: &str = "state";
const FOREIGN_CURSOR: &str = "pagination cursor changed the provider endpoint";
const REPOSITORY_IDENTITY_CHANGED: &str = "repository identity changed";
const BOT_LOGIN_SUFFIX: &str = "[bot]";
const COPILOT_BOT_DATABASE_ID: i64 = 198_982_749;
const COPILOT_REST_LOGIN: &str = "Copilot";
const REST_ISSUE_PATH_SUFFIX: &str = "/issues";
const STATE_OPEN: &str = "open";
const STATE_CLOSED: &str = "closed";

impl GithubAdapter {
    pub async fn list_issues(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
        state: ProviderIssueState,
    ) -> Result<Page<ProviderIssue>> {
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let (state_name, state_filter) = match state {
            ProviderIssueState::Open => (STATE_OPEN, issues::IssueState::OPEN),
            ProviderIssueState::Closed => (STATE_CLOSED, issues::IssueState::CLOSED),
        };
        let mut endpoint = self.client().github_graphql_url()?;
        endpoint
            .query_pairs_mut()
            .append_pair(CURSOR_REPOSITORY_PARAMETER, repository.remote_id().as_str())
            .append_pair(CURSOR_STATE_PARAMETER, state_name);
        let after = cursor_token(&endpoint, state_name, cursor)?;
        let (data, rate_limit) = self
            .client()
            .execute_github_listing::<RepositoryIssues>(issues::Variables {
                owner: owner.to_owned(),
                name: name.to_owned(),
                states: vec![state_filter],
                first: i64::from(DEFAULT_PAGE_SIZE),
                after: after.clone(),
            })
            .await?
            .into_data::<issues::ResponseData>()?;
        let remote = data.repository.ok_or_else(|| wire::rejected("repository"))?;
        let remote_id = remote
            .database_id
            .and_then(|id| u64::try_from(id).ok())
            .ok_or_else(|| wire::rejected("databaseId"))?;
        if RemoteRepositoryId::from_number(remote_id) != *repository.remote_id() {
            return Err(wire::rejected(REPOSITORY_IDENTITY_CHANGED));
        }
        if !remote.has_issues_enabled {
            return Err(Error::ProviderResponse {
                provider: self.scope().instance().kind().label().to_owned(),
                status_code: StatusCode::GONE.as_u16(),
                detail: ConnectionFailure::Protocol.detail().to_owned(),
            });
        }
        let items = remote
            .issues
            .nodes
            .ok_or_else(|| wire::rejected("issues"))?
            .into_iter()
            .map(|node| {
                let node = node.ok_or_else(|| wire::rejected("issues"))?;
                provider_issue(node, self.scope().instance(), repository.locator())
            })
            .collect::<Result<Vec<_>>>()?;
        let page = remote.issues.page_info;
        let next = match (page.has_next_page, page.end_cursor) {
            (false, _) => None,
            (true, Some(token)) if usable(&token) && after.as_ref() != Some(&token) => {
                Some(continuation(&endpoint, &token))
            }
            (true, _) => return Err(wire::rejected("issues next page")),
        };
        Ok(Page { items, next, rate_limit, visited_pages: BTreeSet::new() })
    }
}

fn usable(token: &str) -> bool {
    !token.is_empty() && token.len() <= MAX_PROVIDER_CURSOR_TOKEN_BYTES
}

fn continuation(endpoint: &Url, token: &str) -> Url {
    let mut url = endpoint.clone();
    url.query_pairs_mut().append_pair(PROVIDER_CURSOR_PARAMETER, token);
    url
}

fn rest_cursor(endpoint: &Url, state: &str, url: &Url) -> bool {
    url.origin() == endpoint.origin()
        && url.path().ends_with(REST_ISSUE_PATH_SUFFIX)
        && url.query_pairs().any(|(key, _)| key == PAGE_PARAMETER)
        && url.query_pairs().any(|(key, value)| key == CURSOR_STATE_PARAMETER && value == state)
}

fn cursor_token(endpoint: &Url, state: &str, cursor: PageCursor) -> Result<Option<String>> {
    let url = match cursor {
        PageCursor::First => return Ok(None),
        PageCursor::Next(url) | PageCursor::Walk { url, .. } => url,
    };
    if rest_cursor(endpoint, state, &url) {
        return Ok(None);
    }
    url.query_pairs()
        .find(|(key, _)| key == PROVIDER_CURSOR_PARAMETER)
        .map(|(_, token)| token.into_owned())
        .filter(|token| usable(token) && continuation(endpoint, token) == url)
        .map(Some)
        .ok_or_else(foreign_cursor)
}

fn foreign_cursor() -> Error {
    wire::invalid(FOREIGN_CURSOR)
}

fn bot_login(login: String, database_id: Option<i64>) -> String {
    if database_id == Some(COPILOT_BOT_DATABASE_ID) {
        COPILOT_REST_LOGIN.to_owned()
    } else {
        format!("{login}{BOT_LOGIN_SUFFIX}")
    }
}

fn provider_issue(
    node: issues::RepositoryIssuesRepositoryIssuesNodes,
    instance: &ProviderInstance,
    locator: &RepositoryLocator,
) -> Result<ProviderIssue> {
    use issues::RepositoryIssuesRepositoryIssuesNodesAssignedActorsNodes as Assignee;
    use issues::RepositoryIssuesRepositoryIssuesNodesAuthorOn as AuthorKind;
    let state = match node.state {
        issues::IssueState::OPEN => ProviderRequestState::Open,
        issues::IssueState::CLOSED => ProviderRequestState::Closed,
        issues::IssueState::Other(_) => return Err(wire::rejected("state")),
    };
    let author = match node.author {
        Some(author) => match author.on {
            AuthorKind::Bot(bot) => bot_login(author.login, bot.database_id),
            _ => author.login,
        },
        None => GHOST_LOGIN.to_owned(),
    };
    let assigned = node.assigned_actors;
    let mut assignees = assigned
        .nodes
        .ok_or_else(|| wire::rejected("assignees"))?
        .into_iter()
        .map(|assignee| {
            let login = match assignee.ok_or_else(|| wire::rejected("assignees"))? {
                Assignee::Bot(bot) => bot_login(bot.login, bot.database_id),
                Assignee::Mannequin(mannequin) => mannequin.login,
                Assignee::Organization(organization) => organization.login,
                Assignee::User(user) => user.login,
            };
            wire::bounded_text(&login, "login")
        })
        .collect::<Result<Vec<_>>>()?;
    if assigned.page_info.has_next_page {
        assignees.push(MORE_NOT_SHOWN.to_owned());
    }
    let labels = node.labels.ok_or_else(|| wire::rejected("labels"))?;
    let more_labels = labels.page_info.has_next_page;
    let mut labels = labels
        .nodes
        .ok_or_else(|| wire::rejected("labels"))?
        .into_iter()
        .map(|label| {
            let label = label.ok_or_else(|| wire::rejected("labels"))?;
            wire::bounded_text(&label.name, "name")
        })
        .collect::<Result<Vec<_>>>()?;
    if more_labels {
        labels.push(MORE_NOT_SHOWN.to_owned());
    }
    let number = u64::try_from(node.number).map_err(|_| wire::rejected("number"))?;
    let comments =
        u64::try_from(node.comments.total_count).map_err(|_| wire::rejected("comments"))?;
    let updated_at = Timestamp::parse(&node.updated_at, "updated_at")?;
    let description = wire::prose_str(&node.body, "body")?;
    Ok(ProviderIssue {
        number,
        id: number.to_string(),
        title: wire::bounded_text(&node.title, "title")?,
        author: wire::bounded_text(&author, "login")?,
        state,
        assignee: assignees.first().cloned(),
        assignees,
        labels,
        source: instance.kind(),
        web_url: checked_issue_url(instance, locator, number, &node.url, "html_url")?,
        updated_at_millis: Some(updated_at.epoch_seconds() * MILLISECONDS_PER_SECOND),
        description: (!description.is_empty()).then_some(description),
        comment_count: Some(comments),
        details: None,
    })
}
