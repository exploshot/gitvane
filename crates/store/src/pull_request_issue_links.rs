use shared_errors::{Error, Result};
use shared_types::pull_request_issue_links::{MAX_PULL_REQUEST_ISSUE_LINKS, PullRequestIssueScope};

use crate::SqlStore;
use crate::engine::{PULL_REQUEST_ISSUE_LINKS, RecordKey, Snapshot, WriteSet};

const MAX_PULL_REQUEST_ISSUE_KEY_BYTES: usize = 64;

const INVALID_ISSUE_KEY: &str = "pull request issue key is empty or too long";
const LINK_LIMIT: &str = "pull request issue link limit reached";

fn scope_key(scope: &PullRequestIssueScope) -> RecordKey {
    RecordKey::new().text(&scope.connection_id).text(&scope.remote_id).u64(scope.number)
}

fn linked(snapshot: &Snapshot, scope: &PullRequestIssueScope) -> Result<Vec<String>> {
    Ok(snapshot
        .scan_prefix(&PULL_REQUEST_ISSUE_LINKS, &scope_key(scope))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect())
}

fn validated(issue_key: &str) -> Result<()> {
    if issue_key.is_empty() || issue_key.len() > MAX_PULL_REQUEST_ISSUE_KEY_BYTES {
        return Err(Error::Validation { reason: INVALID_ISSUE_KEY.to_owned() });
    }
    Ok(())
}

impl SqlStore {
    pub async fn link_pull_request_issue(
        &self,
        scope: PullRequestIssueScope,
        issue_key: String,
    ) -> Result<Vec<String>> {
        validated(&issue_key)?;
        self.durable().commit_optimistic(|snapshot| {
            let mut keys = linked(snapshot, &scope)?;
            let mut writes = WriteSet::new();
            if !keys.contains(&issue_key) {
                if keys.len() >= MAX_PULL_REQUEST_ISSUE_LINKS {
                    return Err(Error::Validation { reason: LINK_LIMIT.to_owned() });
                }
                writes.put(
                    &PULL_REQUEST_ISSUE_LINKS,
                    &scope_key(&scope).text(&issue_key),
                    &issue_key,
                )?;
                keys.push(issue_key.clone());
                keys.sort();
            }
            Ok((writes, keys))
        })
    }

    pub async fn unlink_pull_request_issue(
        &self,
        scope: PullRequestIssueScope,
        issue_key: String,
    ) -> Result<Vec<String>> {
        validated(&issue_key)?;
        self.durable().commit_optimistic(|snapshot| {
            let mut keys = linked(snapshot, &scope)?;
            let mut writes = WriteSet::new();
            if keys.contains(&issue_key) {
                writes.delete(&PULL_REQUEST_ISSUE_LINKS, &scope_key(&scope).text(&issue_key))?;
                keys.retain(|key| *key != issue_key);
            }
            Ok((writes, keys))
        })
    }

    pub async fn list_pull_request_issues(
        &self,
        scope: PullRequestIssueScope,
    ) -> Result<Vec<String>> {
        let durable = self.durable_handle();
        self.read(move || linked(&durable.snapshot()?, &scope)).await
    }
}
