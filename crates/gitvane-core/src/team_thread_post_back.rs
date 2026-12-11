use shared_errors::Error;
use shared_types::outbox::{OutboxEnqueue, OutboxOperation, ReplayReport};
use shared_types::provider::{ProviderIssueCommentRequest, ProviderRepository};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use team_docs::{ProviderThread, ThreadComment, ThreadOrigin};
use workspace_runtime::team_thread_mirror::{load_thread_document, persist_thread_document};

use crate::outbox_provider::replay_repository_outbox;
use crate::provider_environment::ProviderEnvironment;

const IDEMPOTENCY_PREFIX: &str = "team-thread";

pub struct PostBackTarget {
    pub snapshot: PullRequestSnapshotKey,
    pub pull_request_id: String,
    pub provider_account_id: String,
    pub repository: ProviderRepository,
    pub expected_head: String,
    pub enqueued_at: i64,
}

pub async fn post_back_local_thread(
    environment: &ProviderEnvironment,
    target: PostBackTarget,
    local_id: &str,
) -> Result<ReplayReport, Error> {
    let store = environment.store();
    let document = load_thread_document(store, &target.snapshot).await?;
    let request = document.request_post_back(local_id)?;
    let idempotency_key = format!("{IDEMPOTENCY_PREFIX}:{local_id}");
    store
        .enqueue_outbox(
            target.pull_request_id,
            OutboxEnqueue {
                idempotency_key: idempotency_key.clone(),
                expected_head: target.expected_head,
                operation: OutboxOperation::Comment(ProviderIssueCommentRequest {
                    repository: target.repository.clone(),
                    number: target.snapshot.number,
                    body: request.body.clone(),
                }),
            },
            target.enqueued_at,
        )
        .await?;
    let report =
        replay_repository_outbox(environment, target.repository, &target.provider_account_id)
            .await?;
    if report.sent.contains(&idempotency_key) {
        let posted = ProviderThread {
            origin: ThreadOrigin {
                provider: target.provider_account_id,
                thread_id: idempotency_key,
            },
            path: request.path,
            line: request.line,
            resolved: false,
            comments: vec![ThreadComment {
                external_id: None,
                author: String::new(),
                body: request.body,
            }],
        };
        document.record_posted(&request.local_id, &posted)?;
        persist_thread_document(store, &target.snapshot, &document)?;
    }
    Ok(report)
}
