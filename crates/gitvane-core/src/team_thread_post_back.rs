use std::sync::Arc;

use providers::contract::time::{Clock, SystemClock};
use providers::transport::SpendCaller;
use sha2::{Digest, Sha256};
use shared_errors::{Error, TeamDocumentRejection};
use shared_types::outbox::{
    OutboxAnchorResolution, OutboxEnqueue, OutboxOperation, OutboxState, ReplayReport,
};
use shared_types::provider::ProviderIssueCommentRequest;
use team_docs::{ThreadComment, ThreadRecord};
use workspace_runtime::pull_request_snapshot::read_pull_request_snapshot;
use workspace_runtime::team_thread_mirror::{load_thread_document, persist_thread_document};

use crate::cli_provider::LinkedAccount;
use crate::outbox_provider::replay_pull_request_outbox;
use crate::outbox_replay::resolve_outbox_anchor;
use crate::pr_fact_refresh::read_only_repository;
use crate::provider_environment::ProviderEnvironment;
use crate::pull_request_snapshots::snapshot_key;

const IDEMPOTENCY_PREFIX: &str = "team-thread";
const SNAPSHOT_NOT_PINNED: &str = "pull request is not pinned";
const PULL_REQUEST_NOT_CACHED: &str = "pull request is not in the local cache";
const MAX_PATH_BYTES: usize = 4096;
const MAX_LINE: u64 = 10_000_000;
const MAX_BODY_BYTES: usize = 65_536;
const THREAD_FIELD_TOO_LARGE: &str = "thread path, line or body exceeds its limit";
const LOGIN_MISSING: &str = "linked account has no login to author the thread";
const NUMBER_UNREPRESENTABLE: &str = "pull request number is not representable";

pub async fn post_back_local_thread(
    store: Arc<store::SqlStore>,
    linked: &LinkedAccount,
    caller: SpendCaller,
    number: u64,
    local_id: &str,
) -> Result<ReplayReport, Error> {
    let key = snapshot_key(linked, &store, number).await?;
    let document = load_thread_document(&store, &key).await?;
    let request = document.request_post_back(local_id)?;
    let manifest = read_pull_request_snapshot(&store, key.clone())
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PULL_REQUEST_SNAPSHOT_TABLE,
            detail: SNAPSHOT_NOT_PINNED.to_owned(),
        })?
        .manifest;
    let cached = linked.cached_repository(&store).await?;
    let pull_request = store
        .find_pull_request_by_provider_repository_and_number(
            cached.id.clone(),
            i32::try_from(number)
                .map_err(|_| Error::Validation { reason: NUMBER_UNREPRESENTABLE.to_owned() })?,
        )
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PULL_REQUEST_TABLE,
            detail: PULL_REQUEST_NOT_CACHED.to_owned(),
        })?;
    let pull_request_id = pull_request.id.as_str().to_owned();
    let repository = read_only_repository(
        &linked.profile.account,
        cached.remote_repository_id,
        cached.full_path,
    );
    let idempotency_key = format!("{IDEMPOTENCY_PREFIX}:{local_id}");
    let existing = store
        .list_outbox(pull_request_id.clone())
        .await?
        .into_iter()
        .find(|entry| entry.idempotency_key == idempotency_key);
    if let Some(entry) = existing {
        if matches!(entry.state, OutboxState::Conflict(_)) {
            resolve_outbox_anchor(
                &store,
                &pull_request_id,
                &idempotency_key,
                OutboxAnchorResolution::SendAsGeneral,
            )
            .await?;
        }
    } else {
        let enqueued = store
            .enqueue_outbox(
                pull_request_id.clone(),
                OutboxEnqueue {
                    idempotency_key: idempotency_key.clone(),
                    expected_head: manifest.head_oid,
                    operation: OutboxOperation::Comment(ProviderIssueCommentRequest {
                        repository: repository.clone(),
                        number,
                        body: request.body.clone(),
                    }),
                },
                SystemClock.unix_seconds()?,
            )
            .await;
        match enqueued {
            Ok(_) => {}
            Err(Error::OutboxIdempotencyKeyAlreadySent { .. }) => {
                document.record_posted(&request.local_id, &idempotency_key)?;
                persist_thread_document(&store, &key, document).await?;
                return Ok(ReplayReport::default());
            }
            Err(error) => return Err(error),
        }
    }
    let environment = ProviderEnvironment::from_store(Arc::clone(&store), caller)?;
    let replayed =
        replay_pull_request_outbox(&environment, repository, &pull_request_id, number).await;
    let sent = replayed.as_ref().is_ok_and(|report| report.sent.contains(&idempotency_key));
    if sent {
        document.record_posted(&request.local_id, &idempotency_key)?;
        persist_thread_document(&store, &key, document).await?;
    }
    replayed
}

pub async fn open_local_thread(
    store: &Arc<store::SqlStore>,
    linked: &LinkedAccount,
    number: u64,
    path: String,
    line: u64,
    body: String,
) -> Result<String, Error> {
    if path.is_empty() {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::EmptyThreadPath });
    }
    if body.is_empty() {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::EmptyThreadBody });
    }
    if line == 0 {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::ThreadLineZero });
    }
    if path.len() > MAX_PATH_BYTES || line > MAX_LINE || body.len() > MAX_BODY_BYTES {
        return Err(Error::Validation { reason: THREAD_FIELD_TOO_LARGE.to_owned() });
    }
    let key = snapshot_key(linked, store, number).await?;
    let document = load_thread_document(store, &key).await?;
    let author = linked
        .account
        .login
        .clone()
        .ok_or(Error::Validation { reason: LOGIN_MISSING.to_owned() })?;
    let local_id = format!(
        "{:x}",
        Sha256::digest(format!("{path}\0{line}\0{body}\0{}", SystemClock.unix_seconds()?))
    );
    document.open_local(
        &local_id,
        ThreadRecord {
            origin: None,
            path: Some(path),
            line: Some(line),
            resolved: false,
            comments: vec![ThreadComment { external_id: None, author, body }],
        },
    )?;
    persist_thread_document(store, &key, document).await?;
    Ok(local_id)
}
