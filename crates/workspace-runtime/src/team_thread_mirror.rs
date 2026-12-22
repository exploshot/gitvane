use std::collections::BTreeMap;
use std::sync::Arc;

use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::MAX_TEAM_DOCUMENT_BYTES;
use shared_types::provider::ProviderReviewComment;
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, SnapshotResource, SnapshotResourceState,
};
use store::{
    PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE, RecordId, SqlStore,
    fresh_team_document_peer, list_team_changes, merge_team_snapshot, migrate_team_document,
};
use team_docs::{
    ProviderThread, TeamDocumentKind, ThreadComment, ThreadDocument, ThreadOrigin, rejected,
};

use crate::branch_review::scoped_document_name;

const LEGACY_NAME_SEPARATOR: char = '/';
const IDENTITY_SEPARATOR: char = '\0';
const RECORD_NOT_CACHED: &str = "thread document identity record is not in the local cache";
const SNAPSHOT_HISTORY_DIVISOR: usize = 2;
const MAX_SNAPSHOT_BYTES: usize = MAX_TEAM_DOCUMENT_BYTES / SNAPSHOT_HISTORY_DIVISOR;

fn not_cached(table: &'static str) -> Error {
    Error::RecordNotFound { table, detail: RECORD_NOT_CACHED.to_owned() }
}

fn scoped_thread_name(repository: &str, number: u64) -> String {
    scoped_document_name(
        TeamDocumentKind::PullRequestThreads.document_prefix(),
        repository,
        &number.to_string(),
    )
}

pub async fn thread_document_name(
    store: &SqlStore,
    key: &PullRequestSnapshotKey,
) -> Result<String> {
    let repository = store
        .find_provider_repository(RecordId::parse(&key.provider_repository_id)?)
        .await?
        .ok_or_else(|| not_cached(PROVIDER_REPOSITORY_TABLE))?;
    let account = store
        .find_provider_account(repository.provider_account_id)
        .await?
        .ok_or_else(|| not_cached(PROVIDER_ACCOUNT_TABLE))?;
    let identity =
        format!("{}{IDENTITY_SEPARATOR}{}", account.origin, repository.remote_repository_id);
    Ok(scoped_thread_name(&identity, key.number))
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
            let root = members.first().ok_or(rejected(TeamDocumentRejection::UnknownThread))?;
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

fn blocking_failed(_: tokio::task::JoinError) -> Error {
    rejected(TeamDocumentRejection::BlockingTaskFailed)
}

fn folded(earlier: &[Vec<u8>], current: &[Vec<u8>]) -> Result<Vec<u8>> {
    let moved = ThreadDocument::new(fresh_team_document_peer()?)?;
    for update in earlier {
        moved.merge_stored(update)?;
    }
    let document = moved.without_provider_threads(fresh_team_document_peer()?)?;
    for update in current {
        document.merge_stored(update)?;
    }
    document.snapshot()
}

async fn holds_changes(store: &Arc<SqlStore>, names: [String; 2]) -> Result<bool> {
    let store = Arc::clone(store);
    tokio::task::spawn_blocking(move || {
        names
            .iter()
            .try_fold(false, |held, name| Ok(held | !list_team_changes(&store, name)?.is_empty()))
    })
    .await
    .map_err(blocking_failed)?
}

async fn require_thread_sweep(store: &SqlStore, key: &PullRequestSnapshotKey) -> Result<()> {
    let Some(manifest) = store.read_pull_request_snapshot(key.clone()).await? else {
        return Ok(());
    };
    for state in manifest.resources {
        if state.resource == SnapshotResource::Threads {
            let due = SnapshotResourceState { swept_at: None, ..state };
            store
                .record_pull_request_snapshot_resource(key.clone(), due, manifest.head_oid.clone())
                .await?;
        }
    }
    Ok(())
}

pub async fn load_thread_document(
    store: &Arc<SqlStore>,
    key: &PullRequestSnapshotKey,
) -> Result<ThreadDocument> {
    let name = thread_document_name(store, key).await?;
    let replaced = [
        scoped_thread_name(&key.provider_repository_id, key.number),
        legacy_thread_document_name(key),
    ];
    if holds_changes(store, replaced.clone()).await? {
        require_thread_sweep(store, key).await?;
    }
    let store = Arc::clone(store);
    tokio::task::spawn_blocking(move || {
        for earlier in &replaced {
            migrate_team_document(&store, earlier, &name, folded)?;
        }
        let document = ThreadDocument::new(fresh_team_document_peer()?)?;
        for update in list_team_changes(&store, &name)? {
            document.merge_stored(&update)?;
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
    let name = thread_document_name(store, key).await?;
    let store = Arc::clone(store);
    tokio::task::spawn_blocking(move || {
        merge_team_snapshot(&store, &name, |stored| {
            for update in stored {
                document.merge_stored(update)?;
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
    let document = load_thread_document(store, key).await?;
    let mirror = document.mirror_provider(threads)?;
    if mirror.mirrored_bytes > MAX_SNAPSHOT_BYTES {
        return Err(rejected(TeamDocumentRejection::SnapshotTooLarge));
    }
    for origin in &mirror.skipped {
        tracing::warn!(
            provider = %origin.provider,
            thread = %origin.thread_id,
            "provider thread too large to mirror"
        );
    }
    persist_thread_document(store, key, document).await
}
