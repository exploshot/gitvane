use shared_types::provider::{ProviderKind, ProviderRepository};

use super::is_browsable;

const ISSUE_PATH: &str = "issues";
const PULL_REQUEST_PATH: &str = "pull";
const MERGE_REQUEST_PATH: &str = "merge_requests";
const COMMIT_PATH: &str = "commit";
const GITLAB_SEPARATOR: &str = "-/";
const YOUTRACK_ISSUE_PATH: &str = "/issue/";
const JIRA_ISSUE_PATH: &str = "/browse/";
const MIN_COMMIT_PREFIX: usize = 7;
const MAX_COMMIT_OID: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownTarget {
    Reference(String),
    Commit(String),
    PullRequest(u64),
}

pub fn markdown_target(
    url: &str,
    repository: &ProviderRepository,
    kind: ProviderKind,
) -> Option<MarkdownTarget> {
    if !is_browsable(url) || !is_browsable(&repository.web_url) {
        return None;
    }
    let path = url.split(['?', '#']).next()?;
    let tail = path.strip_prefix(repository.web_url.trim_end_matches('/'))?.strip_prefix('/')?;
    let tail = match kind {
        ProviderKind::GitHub => tail,
        ProviderKind::GitLab => tail.strip_prefix(GITLAB_SEPARATOR)?,
    };
    let (entity, value) = tail.split_once('/')?;
    match (kind, entity) {
        (_, COMMIT_PATH)
            if (MIN_COMMIT_PREFIX..=MAX_COMMIT_OID).contains(&value.len())
                && value.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            Some(MarkdownTarget::Commit(value.to_owned()))
        }
        (ProviderKind::GitHub, PULL_REQUEST_PATH | ISSUE_PATH)
        | (ProviderKind::GitLab, MERGE_REQUEST_PATH | ISSUE_PATH) => {
            let number: u64 = value.parse().ok()?;
            if number == 0 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            if entity == ISSUE_PATH {
                Some(MarkdownTarget::Reference(format!("{}#{number}", repository.full_path)))
            } else {
                Some(MarkdownTarget::PullRequest(number))
            }
        }
        _ => None,
    }
}

pub fn tracker_markdown_target(
    url: &str,
    connection: &shared_types::TrackerConnection,
) -> Option<MarkdownTarget> {
    if !is_browsable(url) {
        return None;
    }
    let path = url.split(['?', '#']).next()?;
    let tail = path.strip_prefix(connection.base_url.trim_end_matches('/'))?;
    let key = match connection.source {
        shared_types::TrackerSource::YouTrack => {
            let tail = tail.strip_prefix(YOUTRACK_ISSUE_PATH)?;
            match tail.split_once('/') {
                Some((key, slug))
                    if !slug.is_empty() && !slug.contains('/') && slug != "." && slug != ".." =>
                {
                    key
                }
                Some(_) => return None,
                None => tail,
            }
        }
        shared_types::TrackerSource::Jira => tail.strip_prefix(JIRA_ISSUE_PATH)?,
    };
    let reference =
        gitvane_core::issue_references::parse_issue_references(key).into_iter().next()?;
    (reference.kind == gitvane_core::issue_references::IssueReferenceKind::Tracker
        && reference.issue_id.eq_ignore_ascii_case(key))
    .then_some(MarkdownTarget::Reference(reference.issue_id))
}
