use std::collections::BTreeMap;

use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::provider::ProviderReviewComment;
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use store::{SqlStore, append_team_change, list_team_changes};
use team_docs::{ProviderThread, ThreadComment, ThreadDocument, ThreadOrigin};

const THREAD_DOCUMENT_PREFIX: &str = "pr-threads";

pub fn thread_document_name(key: &PullRequestSnapshotKey) -> String {
    format!("{THREAD_DOCUMENT_PREFIX}/{}/{}", key.provider_repository_id, key.number)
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

pub async fn load_thread_document(
    store: &SqlStore,
    key: &PullRequestSnapshotKey,
) -> Result<ThreadDocument> {
    let name = thread_document_name(key);
    let peer = store.team_document_peer(key.provider_repository_id.clone(), name.clone()).await?;
    let document = ThreadDocument::new(peer)?;
    for update in list_team_changes(store, &name)? {
        document.merge(&update)?;
    }
    Ok(document)
}

pub fn persist_thread_document(
    store: &SqlStore,
    key: &PullRequestSnapshotKey,
    document: &ThreadDocument,
) -> Result<()> {
    let updates = document.all_updates()?;
    let digest: String =
        Sha256::digest(&updates).iter().map(|byte| format!("{byte:02x}")).collect();
    append_team_change(store, &thread_document_name(key), &digest, &updates)
}

pub async fn mirror_pull_request_threads(
    store: &SqlStore,
    key: &PullRequestSnapshotKey,
    provider: &str,
    comments: &[ProviderReviewComment],
) -> Result<()> {
    let document = load_thread_document(store, key).await?;
    document.mirror_provider(&provider_threads(provider, comments)?)?;
    persist_thread_document(store, key, &document)
}
