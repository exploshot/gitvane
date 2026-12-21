use std::collections::BTreeSet;

use reqwest::Url;
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderIssue, ProviderIssueState};

use crate::contract::identity::{RemoteRepositoryId, RepositoryIdentity};
use crate::github::{GHOST_LOGIN, GithubAdapter};
use crate::github_graphql::{RepositoryIssues, repository_issues as issues};
use crate::transport::pagination::{DEFAULT_PAGE_SIZE, Page, PageCursor};
use crate::transport::{MAX_PROVIDER_CURSOR_TOKEN_BYTES, PROVIDER_CURSOR_PARAMETER};
use crate::wire;

const CURSOR_REPOSITORY_PARAMETER: &str = "repository";
const CURSOR_STATE_PARAMETER: &str = "state";
const FOREIGN_CURSOR: &str = "pagination cursor changed the provider endpoint";
const REPOSITORY_IDENTITY_CHANGED: &str = "repository identity changed";
const BOT_LOGIN_SUFFIX: &str = "[bot]";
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
        let after = cursor_token(&endpoint, cursor)?;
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
        let items = remote
            .issues
            .nodes
            .ok_or_else(|| wire::rejected("issues"))?
            .into_iter()
            .map(|node| {
                let value = issue_value(node.ok_or_else(|| wire::rejected("issues"))?)?;
                crate::provider_issues::github_issue_row(
                    &value,
                    self.scope().instance(),
                    repository.locator(),
                )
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

fn cursor_token(endpoint: &Url, cursor: PageCursor) -> Result<Option<String>> {
    let url = match cursor {
        PageCursor::First => return Ok(None),
        PageCursor::Next(url) | PageCursor::Walk { url, .. } => url,
    };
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

fn actor_login(login: String, bot: bool) -> String {
    if bot { format!("{login}{BOT_LOGIN_SUFFIX}") } else { login }
}

fn issue_value(node: issues::RepositoryIssuesRepositoryIssuesNodes) -> Result<Value> {
    use issues::RepositoryIssuesRepositoryIssuesNodesAssignedActorsNodes as Assignee;
    use issues::RepositoryIssuesRepositoryIssuesNodesAuthorOn as AuthorKind;
    let state = match node.state {
        issues::IssueState::OPEN => STATE_OPEN,
        issues::IssueState::CLOSED => STATE_CLOSED,
        issues::IssueState::Other(_) => return Err(wire::rejected("state")),
    };
    let author = match node.author {
        Some(author) => {
            let bot = matches!(author.on, AuthorKind::Bot);
            actor_login(author.login, bot)
        }
        None => GHOST_LOGIN.to_owned(),
    };
    let assigned = node.assigned_actors;
    if assigned.page_info.has_next_page {
        return Err(wire::rejected("assignees"));
    }
    let assignees = assigned
        .nodes
        .ok_or_else(|| wire::rejected("assignees"))?
        .into_iter()
        .map(|assignee| {
            let login = match assignee.ok_or_else(|| wire::rejected("assignees"))? {
                Assignee::Bot(bot) => actor_login(bot.login, true),
                Assignee::Mannequin(mannequin) => mannequin.login,
                Assignee::Organization(organization) => organization.login,
                Assignee::User(user) => user.login,
            };
            Ok(json!({ "login": login }))
        })
        .collect::<Result<Vec<_>>>()?;
    let labels = node.labels.ok_or_else(|| wire::rejected("labels"))?;
    if labels.page_info.has_next_page {
        return Err(wire::rejected("labels"));
    }
    let labels = labels
        .nodes
        .ok_or_else(|| wire::rejected("labels"))?
        .into_iter()
        .map(|label| {
            let label = label.ok_or_else(|| wire::rejected("labels"))?;
            Ok(json!({ "name": label.name }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "number": node.number,
        "title": node.title,
        "state": state,
        "html_url": node.url,
        "updated_at": node.updated_at,
        "body": node.body,
        "user": { "login": author },
        "assignees": assignees,
        "labels": labels,
        "comments": node.comments.total_count,
    }))
}
