use std::sync::Arc;

use providers::contract::time::{Clock, SystemClock};
use providers::transport::SpendCaller;
use shared_errors::Error;
use shared_types::outbox::{OutboxEnqueue, OutboxOperation, OutboxState, ReplayReport};
use shared_types::provider::ProviderIssueCommentRequest;
use team_docs::{ProviderThread, ThreadOrigin};
use workspace_runtime::pull_request_snapshot::read_pull_request_snapshot;
use workspace_runtime::team_thread_mirror::{load_thread_document, persist_thread_document};

use crate::cli_provider::LinkedAccount;
use crate::outbox_provider::replay_repository_outbox;
use crate::pr_fact_refresh::read_only_repository;
use crate::provider_environment::ProviderEnvironment;
use crate::pull_request_snapshots::snapshot_key;

const IDEMPOTENCY_PREFIX: &str = "team-thread";
const SNAPSHOT_NOT_PINNED: &str = "pull request is not pinned";
const PULL_REQUEST_NOT_CACHED: &str = "pull request is not in the local cache";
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
            i32::try_from(number).map_err(|_| Error::RecordNotFound {
                table: store::PULL_REQUEST_TABLE,
                detail: NUMBER_UNREPRESENTABLE.to_owned(),
            })?,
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
    let queued = store
        .list_outbox(pull_request_id.clone())
        .await?
        .into_iter()
        .any(|entry| entry.idempotency_key == idempotency_key);
    if !queued {
        store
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
            .await?;
    }
    let environment = ProviderEnvironment::from_store(Arc::clone(&store), caller)?;
    let report =
        replay_repository_outbox(&environment, repository, linked.account.id.as_str()).await?;
    let sent =
        store.list_outbox(pull_request_id).await?.into_iter().any(|entry| {
            entry.idempotency_key == idempotency_key && entry.state == OutboxState::Sent
        });
    if sent {
        let posted = ProviderThread {
            origin: ThreadOrigin {
                provider: manifest.provider_account_id,
                thread_id: idempotency_key,
            },
            path: request.path,
            line: request.line,
            resolved: false,
            comments: request.comments,
        };
        document.record_posted(&request.local_id, &posted)?;
        persist_thread_document(&store, &key, &document)?;
    }
    Ok(report)
}
