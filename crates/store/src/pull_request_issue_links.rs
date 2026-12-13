use std::collections::BTreeMap;

use shared_errors::{Error, Result};
use shared_types::pull_request_issue_links::{MAX_PULL_REQUEST_ISSUE_LINKS, PullRequestIssueScope};

use crate::SqlStore;
use crate::engine::{PULL_REQUEST_ISSUE_LINKS, RecordKey, RecordVersion, Snapshot, WriteSet};

const LINK_LIMIT: &str = "pull request issue link limit reached";
const INVALID_NUMBER: &str = "invalid pull request number in issue link";

fn repository_prefix(account: &str, remote: &str) -> RecordKey {
    RecordKey::new().text(account).text(remote)
}

fn scope_key(scope: &PullRequestIssueScope) -> RecordKey {
    repository_prefix(&scope.provider_account_id, &scope.remote_id).u64(scope.number)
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
    pub async fn set_pull_request_issue(
        &self,
        scope: PullRequestIssueScope,
        issue_key: String,
        linked_wanted: bool,
    ) -> Result<Vec<String>> {
        self.durable().commit_optimistic(|snapshot| {
            let (version, mut keys) = linked(snapshot, &scope)?;
            let mut writes = WriteSet::new();
            if keys.contains(&issue_key) != linked_wanted {
                if linked_wanted {
                    if keys.len() >= MAX_PULL_REQUEST_ISSUE_LINKS {
                        return Err(Error::Validation { reason: LINK_LIMIT.to_owned() });
                    }
                    keys.push(issue_key.clone());
                    keys.sort();
                } else {
                    keys.retain(|key| *key != issue_key);
                }
                writes.put_if(&PULL_REQUEST_ISSUE_LINKS, &scope_key(&scope), version, &keys)?;
            }
            Ok((writes, keys))
        })
    }

    pub async fn repository_issue_links(
        &self,
        provider_account_id: String,
        remote_id: String,
    ) -> Result<BTreeMap<String, Vec<u64>>> {
        let durable = self.durable_handle();
        self.read(move || {
            let prefix = repository_prefix(&provider_account_id, &remote_id);
            let mut links = BTreeMap::<String, Vec<u64>>::new();
            for (key, record) in
                durable.snapshot()?.scan_prefix(&PULL_REQUEST_ISSUE_LINKS, &prefix)?
            {
                let number = key
                    .trailing_u64()
                    .filter(|_| key.as_bytes().len() == prefix.as_bytes().len() + size_of::<u64>())
                    .ok_or_else(|| {
                        crate::error::store_failure(
                            "decode",
                            PULL_REQUEST_ISSUE_LINKS.name(),
                            INVALID_NUMBER,
                        )
                    })?;
                for issue in record.value {
                    links.entry(issue).or_default().push(number);
                }
            }
            Ok(links)
        })
        .await
    }

    pub async fn list_pull_request_issues(
        &self,
        scope: PullRequestIssueScope,
    ) -> Result<Vec<String>> {
        let durable = self.durable_handle();
        self.read(move || Ok(linked(&durable.snapshot()?, &scope)?.1)).await
    }
}
