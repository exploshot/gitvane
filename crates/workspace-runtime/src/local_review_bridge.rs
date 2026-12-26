use std::collections::BTreeSet;
use std::path::Path;

use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::AgentRunId;
use shared_types::agent_bus::{BusReviewBridge, MailboxMode};
use shared_types::{
    LocalPullRequestId, LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewThread,
    LocalReviewThreadListOutcome, UNREADABLE_PLACE,
};
use store::SqlStore;

use crate::agent_author::{PullRequestRef, runs_behind_pull_request};
use crate::agent_bus::BusService;
use crate::blocking::run_blocking;
use crate::code_notes::shown_text;
use crate::local_review_quality::{LocalReviewSnapshotRead, read_snapshot};
use crate::local_review_threads::FILE_GONE;

const MESSAGE_HEADING: &str = "Review comments on local pull request";
const OUTDATED_NOTE: &str = " (outdated)";
const REVIEW_REFERENCE_PREFIX: &str = "local-review";
const LOCAL_REVIEW_TABLE: &str = "local reviews";
const IDENTITY_OPERATION: &str = "local review identity";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommentKey {
    pub thread_id: String,
    pub comment_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnverifiedComment {
    pub key: CommentKey,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalReviewOutbound {
    pub message: Option<String>,
    pub not_included: Vec<String>,
}

struct OpenNote {
    key: CommentKey,
    author: LocalReviewAuthor,
    note: String,
}

// A path is quoted as data.
fn open_notes(threads: &[LocalReviewThread]) -> impl Iterator<Item = OpenNote> {
    threads.iter().filter(|thread| !thread.resolved).flat_map(|thread| {
        let at = format!("{:?} line {}", thread.anchor.file_path, thread.anchor.line_start);
        let place = match &thread.anchor_outcome {
            LocalReviewAnchorOutcome::Orphaned { reason }
                if reason == FILE_GONE || reason == UNREADABLE_PLACE =>
            {
                reason.clone()
            }
            LocalReviewAnchorOutcome::Orphaned { .. } => format!("{at}{OUTDATED_NOTE}"),
            LocalReviewAnchorOutcome::Kept | LocalReviewAnchorOutcome::Moved { .. } => at,
        };
        thread.comments.iter().map(move |comment| OpenNote {
            key: CommentKey { thread_id: thread.id.clone(), comment_id: comment.id.clone() },
            author: comment.author.clone(),
            note: format!("{place}\n{}", shown_text(&comment.body.trim().replace("\r\n", "\n"))),
        })
    })
}

#[must_use]
pub fn unverified_comments(threads: &[LocalReviewThread]) -> Vec<UnverifiedComment> {
    open_notes(threads)
        .filter(|open| open.author == LocalReviewAuthor::Unverified)
        .map(|open| UnverifiedComment { key: open.key, note: open.note })
        .collect()
}

// Only what the person wrote, or chose, goes to an agent.
#[must_use]
pub fn local_review_message(
    id: &str,
    threads: &[LocalReviewThread],
    chosen: &BTreeSet<CommentKey>,
) -> Option<String> {
    let notes: Vec<String> = open_notes(threads)
        .filter(|open| match open.author {
            LocalReviewAuthor::Human => true,
            LocalReviewAuthor::Unverified => chosen.contains(&open.key),
            LocalReviewAuthor::Agent { .. } => false,
        })
        .map(|open| open.note)
        .collect();
    (!notes.is_empty()).then(|| format!("{MESSAGE_HEADING} {id}\n\n{}", notes.join("\n\n")))
}

pub fn read_local_review_message(
    repository: &Path,
    store: &SqlStore,
    id: &LocalPullRequestId,
) -> Result<LocalReviewOutbound> {
    match read_snapshot(repository, store, id)? {
        LocalReviewSnapshotRead::Found {
            threads: LocalReviewThreadListOutcome::Listed { result },
            ..
        } => Ok(LocalReviewOutbound {
            message: local_review_message(id.as_str(), &result.threads, &BTreeSet::new()),
            not_included: unverified_comments(&result.threads)
                .into_iter()
                .map(|comment| comment.note)
                .collect(),
        }),
        LocalReviewSnapshotRead::Found {
            threads: LocalReviewThreadListOutcome::Refused { reason },
            ..
        } => Err(Error::LocalReviewRefused { reason: (&reason).into() }),
        LocalReviewSnapshotRead::Missing => {
            Err(Error::RecordNotFound { table: LOCAL_REVIEW_TABLE, detail: id.as_str().to_owned() })
        }
        LocalReviewSnapshotRead::Unreadable { cause } => {
            Err(Error::LocalReviewRefused { reason: cause.into() })
        }
    }
}

pub async fn receiving_run(
    bus: &BusService,
    store: &SqlStore,
    repository: String,
    id: &str,
) -> Result<Option<AgentRunId>> {
    let pull_request = PullRequestRef::Local(id.to_owned());
    let found = runs_behind_pull_request(store, repository, pull_request, None).await?;
    for run in found.into_iter().flat_map(|found| found.runs) {
        let mailboxes = bus.run_mailboxes(run.run_id).await?;
        if mailboxes.iter().any(|mailbox| mailbox.mode != MailboxMode::Refuse) {
            return Ok(Some(run.run_id));
        }
    }
    Ok(None)
}

pub async fn bridge_local_review(
    bus: &BusService,
    store: &SqlStore,
    repository: String,
    id: &str,
    message: String,
    run: Option<AgentRunId>,
) -> Result<BusReviewBridge> {
    let folder = repository.clone();
    let common =
        run_blocking(IDENTITY_OPERATION, move || git_engine::repository_identity(&folder)).await?;
    if crate::agent_runs::show_repository_choice(store, &common)?
        == Some(shared_types::RepositoryAgentChoice::NotAllowed)
    {
        return Err(Error::AgentRun {
            reason: shared_errors::AgentRunError::RunsNotAllowed { repository_id: repository },
        });
    }
    let repository_key = Sha256::digest(common.as_os_str().as_encoded_bytes());
    let review_ref = format!("{REVIEW_REFERENCE_PREFIX}:{repository_key:x}:{id}");
    let target = run.map(|run| run.to_hex());
    let digest = Sha256::new_with_prefix(message.as_bytes())
        .chain_update(target.into_iter().collect::<String>())
        .finalize();
    let runs = Ok(run.into_iter().collect());
    let (bridge, _) =
        bus.bridge_review_comment(review_ref, format!("{digest:x}"), message, runs).await?;
    Ok(bridge)
}
