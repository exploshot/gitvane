use shared_errors::{Error, Result};
use shared_types::pull_request_issue_links::{MAX_PULL_REQUEST_ISSUE_LINKS, PullRequestIssueScope};

use crate::SqlStore;
use crate::engine::{PULL_REQUEST_ISSUE_LINKS, RecordKey, RecordVersion, Snapshot, WriteSet};

const LINK_LIMIT: &str = "pull request issue link limit reached";

fn scope_key(scope: &PullRequestIssueScope) -> RecordKey {
    RecordKey::new().text(&scope.provider_account_id).text(&scope.remote_id).u64(scope.number)
}

fn linked(
    snapshot: &Snapshot,
    scope: &PullRequestIssueScope,
) -> Result<(RecordVersion, Vec<String>)> {
    Ok(match snapshot.get(&PULL_REQUEST_ISSUE_LINKS, &scope_key(scope))? {
        Some(record) => (record.version, record.value),
        None => (RecordVersion::ABSENT, Vec::new()),
    })
}

impl SqlStore {
    pub async fn link_pull_request_issue(
        &self,
        scope: PullRequestIssueScope,
        issue_key: String,
    ) -> Result<Vec<String>> {
        self.durable().commit_optimistic(|snapshot| {
            let (version, mut keys) = linked(snapshot, &scope)?;
            let mut writes = WriteSet::new();
            if !keys.contains(&issue_key) {
                if keys.len() >= MAX_PULL_REQUEST_ISSUE_LINKS {
                    return Err(Error::Validation { reason: LINK_LIMIT.to_owned() });
                }
                keys.push(issue_key.clone());
                keys.sort();
                writes.put_if(&PULL_REQUEST_ISSUE_LINKS, &scope_key(&scope), version, &keys)?;
            }
            Ok((writes, keys))
        })
    }

    pub async fn unlink_pull_request_issue(
        &self,
        scope: PullRequestIssueScope,
        issue_key: String,
    ) -> Result<Vec<String>> {
        self.durable().commit_optimistic(|snapshot| {
            let (version, mut keys) = linked(snapshot, &scope)?;
            let mut writes = WriteSet::new();
            if keys.contains(&issue_key) {
                keys.retain(|key| *key != issue_key);
                writes.put_if(&PULL_REQUEST_ISSUE_LINKS, &scope_key(&scope), version, &keys)?;
            }
            Ok((writes, keys))
        })
    }

    pub async fn list_pull_request_issues(
        &self,
        scope: PullRequestIssueScope,
    ) -> Result<Vec<String>> {
        let durable = self.durable_handle();
        self.read(move || Ok(linked(&durable.snapshot()?, &scope)?.1)).await
    }
}
