use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::WorkspaceReview;
use shared_types::outbox::{OutboxEnqueue, OutboxEntry, OutboxOperation, ReplayReport};
use shared_types::provider::{
    ProviderRepository, ProviderReviewComment, ProviderReviewReceipt, ProviderReviewSubmit,
};
use shared_types::review_draft_ipc::{ReviewDraftReconciliationStatus, SubmitReviewDraftRequest};

use crate::outbox_replay::{
    AnchorFate, DeliveredReview, DeliveryPresence, OutboxProvider, SendOutcome, deliver_review,
    replay_outbox, withdraw_review,
};
use crate::provider_adapter::{
    ProviderCommentWrite, ReviewSubmission, review_verdict, write_review_comment,
};
use crate::provider_commands::{page_cursor, repository_identity};
use crate::provider_environment::ProviderEnvironment;
use crate::provider_service::{
    ProviderService, pull_request_action_on_provider, submit_review_to_provider,
};
use crate::review_analysis::resolve_review_record;
use crate::review_drafts::{ReviewProviderFuture, reconcile_review_draft_submission_impl};

const MARKER_OPEN: &str = "<!-- gitvane-outbox:";
const MARKER_CLOSE: &str = " -->";
const MARKER_SCAN_PAGES: usize = 20;
const DRAFT_SUBMISSION_EXPLICIT: &str =
    "a review draft is submitted by its author, never by replay";
static REPLAY_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

enum Scan {
    Found,
    Absent,
    Truncated,
}

pub struct ServiceOutboxProvider<'a> {
    pub store: &'a store::SqlStore,
    pub service: &'a ProviderService,
    pub clock: &'a dyn Clock,
    pub repository: ProviderRepository,
    pub number: u64,
}

fn marked(body: &str, key: &str) -> String {
    format!("{body}\n\n{MARKER_OPEN}{key}{MARKER_CLOSE}")
}

fn written(receipt: &ProviderReviewReceipt) -> SendOutcome {
    if receipt.confirmed { SendOutcome::Confirmed } else { SendOutcome::Unconfirmed }
}

impl ServiceOutboxProvider<'_> {
    fn draft_request(&self, review_draft_id: &str) -> SubmitReviewDraftRequest {
        SubmitReviewDraftRequest {
            review_draft_id: review_draft_id.to_owned(),
            repository: self.repository.clone(),
            number: self.number,
        }
    }

    async fn scan(&self, matches: impl Fn(&ProviderReviewComment) -> bool) -> Result<Scan, Error> {
        let connection = self.service.connection(&self.repository.connection_id).await?;
        let identity = repository_identity(connection.adapter.scope(), &self.repository)?;
        let mut cursor = page_cursor(None)?;
        for _ in 0..MARKER_SCAN_PAGES {
            let page = connection.adapter.comments(&identity, self.number, cursor).await?;
            if page.items.iter().any(&matches) {
                return Ok(Scan::Found);
            }
            match page.next_cursor {
                Some(next) => cursor = page_cursor(Some(next))?,
                None => return Ok(Scan::Absent),
            }
        }
        Ok(Scan::Truncated)
    }

    async fn deliver(&self, entry: &OutboxEntry) -> Result<SendOutcome, Error> {
        let key = entry.idempotency_key.as_str();
        match &entry.operation {
            OutboxOperation::Comment(request) => {
                let write = ProviderCommentWrite::IssueComment(
                    shared_types::provider::ProviderIssueCommentRequest {
                        body: marked(&request.body, key),
                        ..request.clone()
                    },
                );
                self.write(&request.repository, write).await
            }
            OutboxOperation::Reply(request) => {
                let write =
                    ProviderCommentWrite::Reply(shared_types::provider::ProviderReplyRequest {
                        body: marked(&request.body, key),
                        ..request.clone()
                    });
                self.write(&request.repository, write).await
            }
            OutboxOperation::ResolveThread(request) => {
                self.write(&request.repository, ProviderCommentWrite::Resolve(request.clone()))
                    .await
            }
            OutboxOperation::Review(request) => {
                let receipt = submit_review_to_provider(
                    self.service,
                    request.repository.clone(),
                    ReviewSubmission {
                        number: request.number,
                        expected_head: request.expected_head.clone(),
                        expected_base: None,
                        verdict: review_verdict(request.action),
                        body: if request.body.is_empty() {
                            String::new()
                        } else {
                            marked(&request.body, key)
                        },
                        comments: Vec::new(),
                    },
                )
                .await?;
                Ok(written(&receipt))
            }
            OutboxOperation::PullRequestAction(request) => {
                let receipt = pull_request_action_on_provider(
                    self.service,
                    request.repository.clone(),
                    request.number,
                    &request.expected_head,
                    &request.action,
                )
                .await?;
                Ok(if receipt.confirmed {
                    SendOutcome::Confirmed
                } else {
                    SendOutcome::Unconfirmed
                })
            }
            OutboxOperation::ReviewDraft { .. } => {
                Err(Error::Validation { reason: DRAFT_SUBMISSION_EXPLICIT.to_owned() })
            }
        }
    }

    async fn write(
        &self,
        repository: &ProviderRepository,
        write: ProviderCommentWrite,
    ) -> Result<SendOutcome, Error> {
        let connection = self.service.connection(&repository.connection_id).await?;
        let receipt =
            write_review_comment(&connection.adapter, connection.can_review(), write).await?;
        Ok(written(&receipt))
    }

    async fn presence(&self, entry: &OutboxEntry) -> Result<DeliveryPresence, Error> {
        let marker = format!("{MARKER_OPEN}{}{MARKER_CLOSE}", entry.idempotency_key);
        match &entry.operation {
            OutboxOperation::ResolveThread(_) | OutboxOperation::PullRequestAction(_) => {
                Ok(DeliveryPresence::NotDelivered)
            }
            OutboxOperation::Review(request) if request.body.is_empty() => {
                Ok(DeliveryPresence::NotDelivered)
            }
            OutboxOperation::ReviewDraft { review_draft_id } => {
                let outcome = reconcile_review_draft_submission_impl(
                    self.store,
                    self.service,
                    self.clock,
                    self.draft_request(review_draft_id),
                )
                .await?;
                Ok(match outcome.status {
                    ReviewDraftReconciliationStatus::Submitted => DeliveryPresence::Delivered,
                    ReviewDraftReconciliationStatus::ReturnedToDraft => {
                        DeliveryPresence::NotDelivered
                    }
                    ReviewDraftReconciliationStatus::Partial
                    | ReviewDraftReconciliationStatus::Staged
                    | ReviewDraftReconciliationStatus::Undetermined => {
                        DeliveryPresence::Undetermined
                    }
                })
            }
            OutboxOperation::Comment(_)
            | OutboxOperation::Reply(_)
            | OutboxOperation::Review(_) => {
                let connection = self.service.connection(&self.repository.connection_id).await?;
                let login = connection.account.login.as_str();
                let found = self
                    .scan(|comment| comment.author.login == login && comment.body.contains(&marker))
                    .await?;
                Ok(match found {
                    Scan::Found => DeliveryPresence::Delivered,
                    Scan::Absent => DeliveryPresence::NotDelivered,
                    Scan::Truncated => DeliveryPresence::Undetermined,
                })
            }
        }
    }

    async fn anchor_fate(&self, entry: &OutboxEntry) -> Result<AnchorFate, Error> {
        match &entry.operation {
            OutboxOperation::Reply(request) => {
                let thread = request.thread_id.as_str();
                let live = self
                    .scan(|comment| {
                        comment.thread_id.as_deref() == Some(thread)
                            && comment.outdated != Some(true)
                    })
                    .await?;
                Ok(if matches!(live, Scan::Found) {
                    AnchorFate::Resolvable
                } else {
                    AnchorFate::Unresolvable
                })
            }
            OutboxOperation::Comment(_)
            | OutboxOperation::ResolveThread(_)
            | OutboxOperation::Review(_)
            | OutboxOperation::PullRequestAction(_)
            | OutboxOperation::ReviewDraft { .. } => Ok(AnchorFate::Resolvable),
        }
    }
}

impl SendOutcome {
    pub fn from_provider_result(outcome: Result<Self, Error>) -> Result<Self, Error> {
        let error = match &outcome {
            Err(Error::Dispatch { source, .. }) => source.as_ref(),
            Err(error) => error,
            Ok(_) => return outcome,
        };
        match error {
            Error::ReviewHeadChanged { .. } => Ok(Self::HeadChanged),
            Error::ProviderRefused { .. } => Ok(Self::Invalid),
            Error::ProviderPermissionDenied { .. } | Error::ProviderSignOnRequired { .. } => {
                Ok(Self::Rejected)
            }
            _ => outcome,
        }
    }
}

impl OutboxProvider for ServiceOutboxProvider<'_> {
    fn send<'a>(&'a self, entry: &'a OutboxEntry) -> ReviewProviderFuture<'a, SendOutcome> {
        Box::pin(async move { SendOutcome::from_provider_result(self.deliver(entry).await) })
    }

    fn delivery<'a>(
        &'a self,
        entry: &'a OutboxEntry,
    ) -> ReviewProviderFuture<'a, DeliveryPresence> {
        Box::pin(self.presence(entry))
    }

    fn anchor<'a>(
        &'a self,
        entry: &'a OutboxEntry,
        _current_head: &'a str,
    ) -> ReviewProviderFuture<'a, AnchorFate> {
        Box::pin(self.anchor_fate(entry))
    }
}

const PROVIDER_REPOSITORY_ABSENT: &str = "outbox replay found no synced provider repository";

async fn replay_pull_request(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    pull_request_id: &str,
    number: u64,
) -> Result<ReplayReport, Error> {
    let provider = outbox_provider(environment, repository, number);
    replay_outbox(environment.store(), &provider, &SystemClock, pull_request_id).await
}

fn outbox_provider<'a>(
    environment: &'a ProviderEnvironment,
    repository: &ProviderRepository,
    number: u64,
) -> ServiceOutboxProvider<'a> {
    ServiceOutboxProvider {
        store: environment.store(),
        service: environment.provider(),
        clock: &SystemClock,
        repository: repository.clone(),
        number,
    }
}

pub async fn deliver_review_submission(
    environment: &ProviderEnvironment,
    repository: ProviderRepository,
    pull_request_id: &str,
    number: u64,
    idempotency_key: &str,
) -> Result<DeliveredReview, Error> {
    let provider = outbox_provider(environment, &repository, number);
    let _exclusive = REPLAY_LOCK.lock().await;
    let store = environment.store();
    deliver_review(store, &provider, &SystemClock, pull_request_id, idempotency_key).await
}

pub async fn withdraw_review_submission(
    environment: &ProviderEnvironment,
    pull_request_id: &str,
    idempotency_key: &str,
) -> Result<Option<OutboxEntry>, Error> {
    let _exclusive = REPLAY_LOCK.lock().await;
    withdraw_review(environment.store(), &SystemClock, pull_request_id, idempotency_key).await
}

pub async fn replay_pull_request_outbox(
    environment: &ProviderEnvironment,
    repository: ProviderRepository,
    pull_request_id: &str,
    number: u64,
) -> Result<ReplayReport, Error> {
    let _exclusive = REPLAY_LOCK.lock().await;
    replay_pull_request(environment, &repository, pull_request_id, number).await
}

pub async fn replay_repository_outbox(
    environment: &ProviderEnvironment,
    repository: ProviderRepository,
    provider_account_id: &str,
) -> Result<ReplayReport, Error> {
    let store = environment.store();
    let record = store
        .find_provider_repository_by_remote_id(
            store::RecordId::parse(provider_account_id)?,
            repository.remote_id.clone(),
        )
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PROVIDER_REPOSITORY_TABLE,
            detail: format!("{PROVIDER_REPOSITORY_ABSENT}: {}", repository.full_path),
        })?;
    let _exclusive = REPLAY_LOCK.lock().await;
    let mut report = ReplayReport::default();
    let mut first_failure = None;
    for (pull_request_id, stored_number) in store.list_pull_request_identities(record.id).await? {
        let number = u64::try_from(stored_number).map_err(|_| Error::Validation {
            reason: PULL_REQUEST_NUMBER_UNREPRESENTABLE.to_owned(),
        })?;
        match replay_pull_request(environment, &repository, pull_request_id.as_str(), number).await
        {
            Ok(replayed) => report.absorb(replayed),
            Err(failure) => {
                first_failure.get_or_insert(failure);
            }
        }
    }
    match first_failure {
        Some(failure) => Err(failure),
        None => Ok(report),
    }
}

const PULL_REQUEST_NUMBER_UNREPRESENTABLE: &str =
    "stored pull request number is not representable as an unsigned number";

pub async fn queue_review_submission(
    environment: &ProviderEnvironment,
    request: ProviderReviewSubmit,
) -> Result<(String, String), Error> {
    let store = environment.store();
    let key = store::RecordId::generate()?.as_str().to_owned();
    let review = WorkspaceReview {
        connection_id: request.repository.connection_id.clone(),
        remote_id: request.repository.remote_id.clone(),
        full_path: request.repository.full_path.clone(),
        number: request.number,
    };
    let (_, _, pull_request) =
        resolve_review_record(&review, store, environment.provider()).await?;
    let pull_request_id = pull_request.id.as_str().to_owned();
    store
        .enqueue_outbox(
            pull_request_id.clone(),
            OutboxEnqueue {
                idempotency_key: key.clone(),
                expected_head: request.expected_head.clone(),
                operation: OutboxOperation::Review(request),
            },
            SystemClock.unix_seconds()?,
        )
        .await?;
    Ok((pull_request_id, key))
}
