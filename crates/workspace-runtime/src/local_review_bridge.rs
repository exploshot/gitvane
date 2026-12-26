use std::path::Path;

use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::AgentRunId;
use shared_types::agent_bus::{BusReviewBridge, MailboxMode};
use shared_types::{
    LocalPullRequestId, LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewThread,
    LocalReviewThreadListOutcome,
};
use store::SqlStore;

use crate::agent_author::{PullRequestRef, runs_behind_pull_request};
use crate::agent_bus::BusService;
use crate::blocking::run_blocking;
use crate::code_notes::shown_text;
use crate::local_review_quality::{LocalReviewSnapshotRead, read_snapshot};

const MESSAGE_HEADING: &str = "Review comments on local pull request";
const OUTDATED_NOTE: &str = " (outdated)";
const REVIEW_REFERENCE_PREFIX: &str = "local-review";
const LOCAL_REVIEW_TABLE: &str = "local reviews";
const IDENTITY_OPERATION: &str = "local review identity";

// Only what the person wrote goes to an agent; a path is quoted as data.
#[must_use]
pub fn local_review_message(id: &str, threads: &[LocalReviewThread]) -> Option<String> {
    let notes: Vec<String> = threads
        .iter()
        .filter(|thread| !thread.resolved)
        .flat_map(|thread| {
            let outdated = match thread.anchor_outcome {
                LocalReviewAnchorOutcome::Orphaned { .. } => OUTDATED_NOTE,
                LocalReviewAnchorOutcome::Kept | LocalReviewAnchorOutcome::Moved { .. } => "",
            };
            thread.comments.iter().filter(|comment| comment.author == LocalReviewAuthor::Human).map(
                move |comment| {
                    format!(
                        "{:?} line {}{outdated}\n{}",
                        thread.anchor.file_path,
                        thread.anchor.line_start,
                        shown_text(&comment.body.trim().replace("\r\n", "\n"))
                    )
                },
            )
        })
        .collect();
    (!notes.is_empty()).then(|| format!("{MESSAGE_HEADING} {id}\n\n{}", notes.join("\n\n")))
}

pub fn read_local_review_message(
    repository: &Path,
    store: &SqlStore,
    id: &LocalPullRequestId,
) -> Result<Option<String>> {
    match read_snapshot(repository, store, id)? {
        LocalReviewSnapshotRead::Found {
            threads: LocalReviewThreadListOutcome::Listed { result },
            ..
        } => Ok(local_review_message(id.as_str(), &result.threads)),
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
