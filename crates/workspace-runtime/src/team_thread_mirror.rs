use std::collections::BTreeMap;
use std::sync::Arc;

use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::provider::ProviderReviewComment;
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use store::{
    SqlStore, fresh_team_document_peer, list_team_changes, merge_team_snapshot,
    migrate_team_document,
};
use team_docs::{
    MAX_DOCUMENT_BYTES, ProviderThread, TeamDocumentKind, ThreadComment, ThreadDocument,
    ThreadOrigin,
};

use crate::branch_review::scoped_document_name;

const LEGACY_NAME_SEPARATOR: char = '/';
const MAX_THREAD_BYTES: usize = 1_048_576;
const SNAPSHOT_HISTORY_DIVISOR: usize = 2;
const MAX_SNAPSHOT_BYTES: usize = MAX_DOCUMENT_BYTES / SNAPSHOT_HISTORY_DIVISOR;

pub fn thread_document_name(key: &PullRequestSnapshotKey) -> String {
    scoped_document_name(
        TeamDocumentKind::PullRequestThreads.document_prefix(),
        &key.provider_repository_id,
        &key.number.to_string(),
    )
}

fn legacy_thread_document_name(key: &PullRequestSnapshotKey) -> String {
    format!(
        "{}{LEGACY_NAME_SEPARATOR}{}{LEGACY_NAME_SEPARATOR}{}",
        TeamDocumentKind::PullRequestThreads.document_prefix(),
        key.provider_repository_id,
        key.number
    )
}

pub fn provider_threads(
    provider: &str,
    comments: &[ProviderReviewComment],
) -> Result<Vec<ProviderThread>> {
    let mut grouped: BTreeMap<&str, Vec<&ProviderReviewComment>> = BTreeMap::new();
    for (thread_id, comment) in comments
        .iter()
        .filter_map(|comment| comment.thread_id.as_deref().map(|thread_id| (thread_id, comment)))
    {
        grouped.entry(thread_id).or_default().push(comment);
    }
    grouped
        .into_iter()
        .map(|(thread_id, members)| {
            let root = members
                .first()
                .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::UnknownThread })?;
            Ok(ProviderThread {
                origin: ThreadOrigin {
                    provider: provider.to_owned(),
                    thread_id: thread_id.to_owned(),
                },
                path: root.path.clone(),
                line: root.line,
                resolved: members.iter().any(|member| member.resolved == Some(true)),
                comments: members
                    .iter()
                    .map(|member| ThreadComment {
                        external_id: Some(member.id.clone()),
                        author: member.author.login.clone(),
                        body: member.body.clone(),
                    })
                    .collect(),
            })
        })
        .collect()
}

fn require_bounded(threads: &[ProviderThread]) -> Result<()> {
    let mut snapshot_bytes = 0usize;
    for thread in threads {
        let thread_bytes = thread_size(thread);
        if thread_bytes > MAX_THREAD_BYTES {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::ThreadTooLarge });
        }
        snapshot_bytes = snapshot_bytes.saturating_add(thread_bytes);
    }
    if snapshot_bytes > MAX_SNAPSHOT_BYTES {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::SnapshotTooLarge });
    }
    Ok(())
}

fn thread_size(thread: &ProviderThread) -> usize {
    let comments: usize = thread
        .comments
        .iter()
        .map(|comment| {
            comment.author.len()
                + comment.body.len()
                + comment.external_id.as_ref().map_or(0, String::len)
        })
        .sum();
    comments
        + thread.path.as_ref().map_or(0, String::len)
        + thread.origin.provider.len()
        + thread.origin.thread_id.len()
}

fn blocking_failed(_: tokio::task::JoinError) -> Error {
    Error::TeamDocument { reason: TeamDocumentRejection::BlockingTaskFailed }
}

pub async fn load_thread_document(
    store: &Arc<SqlStore>,
    key: &PullRequestSnapshotKey,
) -> Result<ThreadDocument> {
    let store = Arc::clone(store);
    let name = thread_document_name(key);
    let legacy = legacy_thread_document_name(key);
    tokio::task::spawn_blocking(move || {
        migrate_team_document(&store, &legacy, &name, |updates| {
            let migrated = ThreadDocument::new(fresh_team_document_peer()?)?;
            for update in updates {
                migrated.merge(update)?;
            }
            migrated.snapshot()
        })?;
        let document = ThreadDocument::new(fresh_team_document_peer()?)?;
        for update in list_team_changes(&store, &name)? {
            document.merge(&update)?;
        }
        Ok(document)
    })
    .await
    .map_err(blocking_failed)?
}

pub async fn persist_thread_document(
    store: &Arc<SqlStore>,
    key: &PullRequestSnapshotKey,
    document: ThreadDocument,
) -> Result<()> {
    let store = Arc::clone(store);
    let name = thread_document_name(key);
    tokio::task::spawn_blocking(move || {
        merge_team_snapshot(&store, &name, |stored| {
            for update in stored {
                document.merge(update)?;
            }
            document.snapshot()
        })
    })
    .await
    .map_err(blocking_failed)?
}

pub async fn mirror_pull_request_threads(
    store: &Arc<SqlStore>,
    key: &PullRequestSnapshotKey,
    threads: &[ProviderThread],
) -> Result<()> {
    require_bounded(threads)?;
    let document = load_thread_document(store, key).await?;
    document.mirror_provider(threads)?;
    persist_thread_document(store, key, document).await
}
