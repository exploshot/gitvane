use crate::record_seed::SeedStore;

use crate::common;

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitvane_cli::commands::pr::{
    bind_review_tab_repository, forward_link_output, resolve_local_forward_link,
};
use gitvane_cli::commands::review_provider::{shown_review, submit_confirmed};
use gitvane_core::provider_commands::{
    ProviderCommandConnection, ProviderCommandSource, ProviderFuture,
};
use gitvane_core::repository_provider_links::{
    link_review_tab_repository_impl, repository_link_discovery,
};
use gitvane_core::review_drafts::ConnectedAccountIdentity;
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{ChangeRequest, JobLog, RepositorySummary, ReviewVerdict};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind as DomainProviderKind,
    RemoteRepositoryId, RepositoryIdentity, RepositoryLocator,
};
use providers::token_scope::TokenWriteAccess;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{Page, PageCursor};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::ForwardRepositoryLinkResolution;
use shared_types::provider::{
    ProviderCheckPage, ProviderCommentPage, ProviderFilePage, ProviderIssue, ProviderIssueState,
    ProviderPullRequestAction, ProviderPullRequestActionReceipt, ProviderRepository,
    ProviderReviewAction, ProviderReviewReceipt, ProviderReviewSubmit,
};
use shared_types::review_draft_ipc::SubmitReviewDraftReceipt;

const SUBMISSION_LINK_WAIT: Duration = Duration::from_millis(250);
const SUBMISSION_REMOTE: &str = "git@github.com:owner/first.git";
const SUBMISSION_REMOTE_ID: &str = "42";
const REASSIGNED_REMOTE_ID: &str = "43";
const SUBMISSION_ACCOUNT_ID: &str = "1";
fn invoke(
    fixture: &common::Fixture,
    arguments: &[&str],
    json_output: bool,
) -> std::process::Output {
    let data_dir = fixture.temp.path().join("app-data");
    drop(store::open_peer_sql_store(&data_dir).unwrap());
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.args(arguments).arg("--repo").arg(&fixture.path);
    if json_output {
        command.arg("--json");
    }
    command.env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir).output().unwrap()
}

fn submission_payload() -> String {
    json!({
        "repository": {
            "connectionId": "fixture",
            "remoteId": "repository",
            "fullPath": "owner/repository",
            "webUrl": "https://example.invalid/owner/repository",
            "canWrite": true
        },
        "number": 7,
        "expectedHead": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "action": "comment",
        "body": "review body"
    })
    .to_string()
}

#[test]
fn provider_submission_rejects_an_invalid_confirmation_before_account_access() {
    let fixture = common::repository();
    let payload = submission_payload();
    let args = ["review", "provider", "submit", "--payload", &payload, "--confirm", "bad"];
    let output = invoke(&fixture, &args, true);
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "validation");
    assert_eq!(reply["class"], "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("confirmation token"));
    assert!(reply.get("result").is_none());

    let output = invoke(&fixture, &args, false);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("confirmation token"));
}

#[test]
fn draft_lifecycle_refuses_a_missing_draft_without_mutation() {
    let fixture = common::repository();
    let output =
        invoke(&fixture, &["review", "draft", "discard", "--review-draft-id", "missing"], true);
    assert!(output.stderr.is_empty());
    assert_ne!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(reply.get("result").is_none());
}

struct FakeSubmissionSource {
    submissions: AtomicUsize,
    confirmed: bool,
    blocker: Option<SubmissionBlocker>,
}

struct SubmissionBlocker {
    started: tokio::sync::mpsc::UnboundedSender<()>,
    release: Arc<tokio::sync::Notify>,
}

fn unavailable<'a, T>() -> ProviderFuture<'a, T> {
    Box::pin(async {
        Err(Error::Validation { reason: "unused fake provider operation".to_owned() })
    })
}

fn submission_scope() -> AccountScope {
    let instance = ProviderInstance::new(
        DomainProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new(SUBMISSION_ACCOUNT_ID).unwrap())
}

struct FakeSubmissionConnection {
    scope: AccountScope,
}

impl ProviderCommandConnection for FakeSubmissionConnection {
    fn scope(&self) -> &AccountScope {
        &self.scope
    }

    fn can_review(&self) -> bool {
        true
    }

    fn token_write_access<'a>(&'a self) -> ProviderFuture<'a, TokenWriteAccess> {
        Box::pin(async { Ok(TokenWriteAccess::Granted) })
    }

    fn repository<'a>(
        &'a self,
        locator: &'a RepositoryLocator,
    ) -> ProviderFuture<'a, RepositorySummary> {
        Box::pin(async move {
            Ok(crate::common::repository_summary(
                RemoteRepositoryId::new(SUBMISSION_REMOTE_ID)?,
                &locator.full_path(),
                &format!("https://github.com/{}", locator.full_path()),
            ))
        })
    }

    fn repository_by_remote_id<'a>(
        &'a self,
        _remote_id: &'a RemoteRepositoryId,
    ) -> ProviderFuture<'a, RepositorySummary> {
        unavailable()
    }

    fn issues<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _cursor: PageCursor,
        _state: ProviderIssueState,
    ) -> ProviderFuture<'a, Page<ProviderIssue>> {
        unavailable()
    }

    fn issue<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, ProviderIssue> {
        unavailable()
    }

    fn request<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, ChangeRequest> {
        unavailable()
    }

    fn review_decision<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, Option<shared_types::PrReviewDecision>> {
        unavailable()
    }

    fn pull_request_events<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<shared_types::provider::ProviderPullRequestTimeline>>
    {
        unavailable()
    }

    fn files<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
        _cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderFilePage> {
        unavailable()
    }

    fn comments<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
        _cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderCommentPage> {
        unavailable()
    }

    fn checks<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _request: &'a ChangeRequest,
        _cursor: PageCursor,
        _statuses: bool,
    ) -> ProviderFuture<'a, ProviderCheckPage> {
        unavailable()
    }

    fn approvals<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<()>> {
        unavailable()
    }

    fn job_log<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _check_id: &'a str,
        _search_query: Option<&'a str>,
    ) -> ProviderFuture<'a, JobLog> {
        unavailable()
    }

    fn write_review_comment<'a>(
        &'a self,
        _write: gitvane_core::provider_adapter::ProviderCommentWrite,
    ) -> ProviderFuture<'a, shared_types::provider::ProviderReviewReceipt> {
        unavailable()
    }

    fn post_issue_comment<'a>(
        &'a self,
        _request: shared_types::provider::ProviderIssueCommentRequest,
    ) -> ProviderFuture<'a, shared_types::provider::ProviderIssueCommentOutcome> {
        unavailable()
    }
}

impl ProviderCommandSource for FakeSubmissionSource {
    fn connection<'a>(
        &'a self,
        _id: &'a str,
    ) -> ProviderFuture<'a, Arc<dyn ProviderCommandConnection>> {
        Box::pin(async {
            let connection: Arc<dyn ProviderCommandConnection> =
                Arc::new(FakeSubmissionConnection { scope: submission_scope() });
            Ok(connection)
        })
    }

    fn registered_account_id<'a>(
        &'a self,
        _connection_id: &'a str,
    ) -> ProviderFuture<'a, store::RecordId> {
        unavailable()
    }

    fn cached_repository_path(
        &self,
        _account_id: store::RecordId,
        _remote_id: String,
    ) -> ProviderFuture<'_, String> {
        unavailable()
    }

    fn require_registered_account<'a>(
        &'a self,
        _connection_id: &'a str,
        _account_id: &'a store::RecordId,
    ) -> ProviderFuture<'a, ()> {
        unavailable()
    }

    fn submit_review(
        &self,
        _repository: ProviderRepository,
        _number: u64,
        _expected_head: String,
        _verdict: ReviewVerdict,
        _body: String,
    ) -> ProviderFuture<'_, ProviderReviewReceipt> {
        self.submissions.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if let Some(blocker) = &self.blocker {
                blocker.started.send(()).expect("submission began");
                blocker.release.notified().await;
            }
            Ok(ProviderReviewReceipt {
                confirmed: self.confirmed,
                receipt_id: Some("fake-review".to_owned()),
                detail: "review submitted".to_owned(),
            })
        })
    }
    fn pull_request_action(
        &self,
        _repository: ProviderRepository,
        _number: u64,
        _expected_head: String,
        _action: ProviderPullRequestAction,
    ) -> ProviderFuture<'_, ProviderPullRequestActionReceipt> {
        unavailable()
    }
}

struct LinkedSubmissionFixture {
    _repository: common::Fixture,
    sql: Arc<store::SqlStore>,
    local: gitvane_cli::target::Local,
    link: store::RepositoryProviderLinkRecord,
    provider_repository: store::ProviderRepositoryRecord,
}

async fn linked_submission_fixture() -> LinkedSubmissionFixture {
    let fixture = common::repository();
    let sql =
        Arc::new(store::open_app_sql_store(&fixture.temp.path().join("app-data")).expect("store"));
    let local = gitvane_cli::target::Local::open(
        fixture.path.clone(),
        fixture.path.clone(),
        fixture.path.clone(),
        false,
        false,
        None,
    )
    .expect("local checkout");
    let local_id = store::RecordId::generate().expect("local id");
    let account_id = store::RecordId::generate().expect("account id");
    let first_id = store::RecordId::generate().expect("provider repository id");
    sql.upsert_provider_account(store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("host"),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "fixture".to_owned(),
        credential_reference: store::CredentialReference::parse("keychain:fixture")
            .expect("credential reference"),
        login: Some("fixture".to_owned()),
    })
    .await
    .expect("account stored");
    let first = store::ProviderRepositoryRecord {
        id: first_id,
        provider_account_id: account_id.clone(),
        remote_repository_id: "42".to_owned(),
        display_name: "first".to_owned(),
        full_path: "owner/first".to_owned(),
    };
    sql.seed_provider_repository(first.clone()).await.expect("first repository");
    let common = local.admission().expect("admission").common().to_path_buf();
    let repository = store::RepositoryRecord {
        id: local_id,
        canonical_git_dir: store::LocalDirectoryPath::parse(common.to_str().expect("git dir"))
            .expect("local path"),
        display_name: "fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    let expected = match sql
        .persist_repository_provider_link(repository, first.clone(), 1)
        .await
        .expect("initial link")
    {
        store::RepositoryProviderLinkOutcome::Linked(link) => link,
        other => panic!("unexpected initial link: {other:?}"),
    };
    LinkedSubmissionFixture {
        _repository: fixture,
        sql,
        local,
        link: expected,
        provider_repository: first,
    }
}

#[tokio::test]
async fn gv_superseded_local_link_is_unavailable_until_explicit_relink() {
    let fixture = linked_submission_fixture().await;
    fixture._repository.repo.remote("origin", SUBMISSION_REMOTE).expect("matching remote");
    let replacement = fixture
        .sql
        .supersede_provider_repository_path(
            fixture.provider_repository.clone(),
            REASSIGNED_REMOTE_ID.to_owned(),
            fixture.provider_repository.full_path.clone(),
        )
        .await
        .expect("path reassigned to replacement project");
    let unavailable = resolve_local_forward_link(&fixture.local, &fixture.sql)
        .await
        .expect("typed forward resolution");
    assert_eq!(
        unavailable.resolution,
        ForwardRepositoryLinkResolution::Superseded {
            full_path: fixture.provider_repository.full_path.clone(),
            replacement_remote_id: Some(REASSIGNED_REMOTE_ID.to_owned())
        }
    );
    let output = forward_link_output(&unavailable).expect("CLI output");
    assert_ne!(output.exit_code(), 0);
    assert_eq!(output.result["resolution"]["kind"], "superseded");
    assert_eq!(output.result["resolution"]["replacementRemoteId"], REASSIGNED_REMOTE_ID);
    assert!(output.text.contains(REASSIGNED_REMOTE_ID));
    let common = fixture.local.admission().expect("local admission").common().to_path_buf();
    let discovery = gitvane_core::repository_provider_links::repository_link_discovery(
        &fixture._repository.path,
        &common,
    )
    .expect("admitted checkout discovery");
    let account_resolution =
        gitvane_core::cli_provider::resolve_linked_account(&fixture.sql, discovery).await;
    assert!(matches!(
        account_resolution,
        Err(Error::ProviderRepositoryIdentityChanged { full_path })
            if full_path == fixture.provider_repository.full_path
    ));
    let existing = fixture
        .sql
        .find_repository_provider_link_by_local_repository(fixture.link.local_repository_id.clone())
        .await
        .expect("existing local link lookup")
        .expect("superseded link retained for explicit relink");
    assert_eq!(existing.provider_repository_id, fixture.provider_repository.id);

    let relinked = bind_review_tab_repository(
        &fixture.sql,
        &fixture.local,
        &submission_identity(),
        &submission_scope().id(),
        REASSIGNED_REMOTE_ID,
        None,
    )
    .await
    .expect("explicit gv relink");
    assert_eq!(relinked.exit_code(), 0);
    let current = fixture
        .sql
        .find_repository_provider_link_by_local_repository(fixture.link.local_repository_id.clone())
        .await
        .expect("relinked local lookup")
        .expect("local link retained");
    assert_eq!(current.provider_repository_id, replacement.id);
    let resolved = resolve_local_forward_link(&fixture.local, &fixture.sql)
        .await
        .expect("forward resolution after relink");
    assert!(matches!(resolved.resolution, ForwardRepositoryLinkResolution::Resolved { .. }));
}

fn submission_request(repository: &store::ProviderRepositoryRecord) -> ProviderReviewSubmit {
    ProviderReviewSubmit {
        repository: ProviderRepository {
            connection_id: submission_scope().id(),
            remote_id: repository.remote_repository_id.clone(),
            full_path: repository.full_path.clone(),
            web_url: "https://example.invalid/owner/first".to_owned(),
            can_write: true,
        },
        number: 7,
        expected_head: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        action: ProviderReviewAction::Comment,
        body: "review body".to_owned(),
    }
}

#[tokio::test]
async fn gv_provider_submit_calls_the_adapter_exactly_once_with_human_and_json_output() {
    let fixture = linked_submission_fixture().await;
    let source = Arc::new(FakeSubmissionSource {
        submissions: AtomicUsize::new(0),
        confirmed: true,
        blocker: None,
    });
    let request = submission_request(&fixture.provider_repository);
    let output = submit_confirmed(
        Arc::clone(&source),
        Arc::clone(&fixture.sql),
        &fixture.local,
        fixture.link,
        fixture.provider_repository,
        request,
    )
    .await
    .expect("admitted submission");
    assert_eq!(output.command, "review.provider.submit");
    assert_eq!(output.result["confirmed"], true);
    assert_eq!(output.result["receiptId"], "fake-review");
    assert_eq!(output.text, "review submitted\n");
    let reply: Value =
        serde_json::from_str(&gitvane_cli::Reply::from_output(&output).to_json().unwrap()).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"], output.result);
    assert_eq!(source.submissions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn gv_review_submissions_report_unconfirmed_receipts_as_typed_failures() {
    let fixture = linked_submission_fixture().await;
    let source = Arc::new(FakeSubmissionSource {
        submissions: AtomicUsize::new(0),
        confirmed: false,
        blocker: None,
    });
    let request = submission_request(&fixture.provider_repository);
    let output = submit_confirmed(
        Arc::clone(&source),
        Arc::clone(&fixture.sql),
        &fixture.local,
        fixture.link,
        fixture.provider_repository,
        request,
    )
    .await
    .expect("admitted submission");
    assert_eq!(output.result["confirmed"], false);
    assert_eq!(source.submissions.load(Ordering::SeqCst), 1);
    assert_eq!(output.exit_code(), 5);
    let reply: Value =
        serde_json::from_str(&gitvane_cli::Reply::from_output(&output).to_json().unwrap()).unwrap();
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["code"], "incomplete_outcome", "{reply}");
    assert_eq!(reply["result"], output.result);
    let draft_output =
        gitvane_cli::commands::review::submit_review_output(SubmitReviewDraftReceipt {
            confirmed: false,
            receipt_id: None,
            detail: "provider write is unconfirmed".to_owned(),
        })
        .unwrap();
    assert_eq!(draft_output.exit_code(), gitvane_cli::reply::EXIT_CONFLICT);
    let reply: Value =
        serde_json::from_str(&gitvane_cli::Reply::from_output(&draft_output).to_json().unwrap())
            .unwrap();
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "incomplete_outcome");
    assert_eq!(reply["class"], "conflict");
    assert_eq!(reply["command"], "review.submit");
    assert_eq!(reply["result"]["confirmed"], false);
}

#[tokio::test]
async fn gv_provider_submit_rechecks_the_link_after_provider_read() {
    let fixture = linked_submission_fixture().await;
    let second = store::ProviderRepositoryRecord {
        id: store::RecordId::generate().expect("second repository id"),
        provider_account_id: fixture.provider_repository.provider_account_id.clone(),
        remote_repository_id: "43".to_owned(),
        display_name: "second".to_owned(),
        full_path: "owner/second".to_owned(),
    };
    fixture.sql.seed_provider_repository(second.clone()).await.expect("second repository");
    let repository = fixture
        .sql
        .find_repository(fixture.link.local_repository_id.clone())
        .await
        .expect("local repository lookup")
        .expect("local repository");
    fixture
        .sql
        .relink_repository_provider_link(repository, second, 2)
        .await
        .expect("concurrent relink");
    let source = Arc::new(FakeSubmissionSource {
        submissions: AtomicUsize::new(0),
        confirmed: true,
        blocker: None,
    });
    let request = submission_request(&fixture.provider_repository);
    let result = submit_confirmed(
        Arc::clone(&source),
        fixture.sql,
        &fixture.local,
        fixture.link,
        fixture.provider_repository,
        request,
    )
    .await;
    assert!(
        matches!(&result, Err(gitvane_cli::Failure::Local(Error::Validation { .. }))),
        "{result:?}"
    );
    assert_eq!(source.submissions.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn gv_provider_submit_requires_repository_mutation_admission() {
    let fixture = linked_submission_fixture().await;
    std::fs::rename(
        fixture._repository.path.join(".git"),
        fixture._repository.path.join(".git-unavailable"),
    )
    .expect("make checkout unavailable");
    let source = Arc::new(FakeSubmissionSource {
        submissions: AtomicUsize::new(0),
        confirmed: true,
        blocker: None,
    });
    let request = submission_request(&fixture.provider_repository);
    let result = submit_confirmed(
        Arc::clone(&source),
        fixture.sql,
        &fixture.local,
        fixture.link,
        fixture.provider_repository,
        request,
    )
    .await;
    assert!(result.is_err());
    assert_eq!(source.submissions.load(Ordering::SeqCst), 0);
}

fn transition_draft(
    data_dir: &Path,
    draft_id: &store::RecordId,
    expected: store::OutboxState,
    next: store::OutboxState,
    updated_at: i64,
) {
    let sql = store::open_peer_sql_store(data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime
        .block_on(sql.transition_review_draft_state(draft_id.clone(), expected, next, updated_at))
        .unwrap();
}

fn submission_identity() -> ConnectedAccountIdentity {
    ConnectedAccountIdentity {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("host"),
        origin: InstanceOrigin::parse("https://github.com").expect("origin"),
        remote_account_id: "fixture".to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn gv_link_from_second_checkout_waits_for_provider_submission() {
    let LinkedSubmissionFixture {
        _repository,
        sql,
        local,
        link: original_link,
        provider_repository,
    } = linked_submission_fixture().await;
    let second = common::repository();
    second.repo.remote("origin", SUBMISSION_REMOTE).expect("matching remote");
    let second_local = gitvane_cli::target::Local::open(
        second.path.clone(),
        second.path.clone(),
        second.path.clone(),
        false,
        false,
        None,
    )
    .expect("second checkout");
    let (started, mut ready) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let source = Arc::new(FakeSubmissionSource {
        submissions: AtomicUsize::new(0),
        confirmed: true,
        blocker: Some(SubmissionBlocker { started, release: Arc::clone(&release) }),
    });
    let request = submission_request(&provider_repository);
    let submission_store = Arc::clone(&sql);
    let submission_link = original_link.clone();
    let submission = tokio::spawn(async move {
        submit_confirmed(
            source,
            submission_store,
            &local,
            submission_link,
            provider_repository,
            request,
        )
        .await
    });
    ready.recv().await.expect("provider submission started");
    let identity = submission_identity();
    let link_store = Arc::clone(&sql);
    let mut link = tokio::spawn(async move {
        let common = second_local.admission().expect("second admission").common().to_path_buf();
        second_local
            .stack_mutation(
                workspace_runtime::jobs::MutationInterruption::Unsupported,
                move |canonical, context| {
                    context.checkpoint()?;
                    let discovery = repository_link_discovery(&canonical, &common)?;
                    gitvane_core::stack_journal::block_on(link_review_tab_repository_impl(
                        &link_store,
                        &identity,
                        "fixture",
                        "42",
                        discovery,
                    ))
                },
            )
            .await
    });
    let blocked = tokio::time::timeout(SUBMISSION_LINK_WAIT, &mut link).await.is_err();
    let unchanged = sql
        .find_repository_provider_link_by_provider_repository(
            original_link.provider_repository_id.clone(),
        )
        .await
        .expect("link lookup")
        .expect("link retained");
    release.notify_one();
    submission.await.expect("submission task").expect("submission succeeded");
    link.await.expect("link task").expect("link succeeded");
    assert!(blocked, "second checkout link crossed provider submission");
    assert_eq!(unchanged, original_link);
    let moved = sql
        .find_repository_provider_link_by_provider_repository(
            original_link.provider_repository_id.clone(),
        )
        .await
        .expect("moved link lookup")
        .expect("moved link");
    assert_ne!(moved.local_repository_id, original_link.local_repository_id);
}

#[test]
fn gv_reconciles_reopens_confirms_and_recovers_a_submitting_draft() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let local_id = store::RecordId::generate().unwrap();
    let account_id = store::RecordId::generate().unwrap();
    let repository_id = store::RecordId::generate().unwrap();
    let pull_request_id = store::RecordId::generate().unwrap();
    let draft_id = store::RecordId::generate().unwrap();
    let oid = store::CommitOid::parse(&fixture.head.to_string()).unwrap();
    let common = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    runtime.block_on(async {
        sql.seed_repository(store::RepositoryRecord {
            id: local_id.clone(),
            canonical_git_dir: store::LocalDirectoryPath::parse(common.to_str().unwrap()).unwrap(),
            display_name: "fixture".to_owned(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .unwrap();
        sql.upsert_provider_account(store::ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").unwrap(),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "fixture".to_owned(),
            credential_reference: store::CredentialReference::parse("keychain:fixture").unwrap(),
            login: Some("fixture".to_owned()),
        })
        .await
        .unwrap();
        sql.seed_provider_repository(store::ProviderRepositoryRecord {
            id: repository_id.clone(),
            provider_account_id: account_id,
            remote_repository_id: "42".to_owned(),
            display_name: "fixture".to_owned(),
            full_path: "fixture/repository".to_owned(),
        })
        .await
        .unwrap();
        sql.upsert_pull_request(store::PullRequestRecord {
            id: pull_request_id.clone(),
            provider_repository_id: repository_id,
            remote_pull_request_id: "7".to_owned(),
            number: 7,
            title: "fixture review".to_owned(),
            state: store::PullRequestState::Open,
            head_oid: oid.clone(),
            fetched_at: 1,
            base_oid: Some(oid.clone()),
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),

            display: Default::default(),
        })
        .await
        .unwrap();
        sql.save_review_draft(
            store::ReviewDraftRecord {
                id: draft_id.clone(),
                pull_request_id: pull_request_id.clone(),
                local_repository_id: local_id,
                worktree_id: None,
                base_oid: oid.clone(),
                head_oid: oid,
                state: store::OutboxState::Queued,
                verdict: store::ReviewDraftVerdict::Commented,
                body: "review body".to_owned(),
                updated_at: 1,
            },
            vec![],
            None,
        )
        .await
        .unwrap();
    });
    drop(runtime);
    drop(sql);

    let id = draft_id.as_str();
    let show = ["review", "draft", "show", "--pull-request-id", pull_request_id.as_str()];
    let shown = invoke(&fixture, &show, true);
    assert_eq!(shown.status.code(), Some(0));
    let shown: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(shown["command"], "review.draft.show");
    assert_eq!(shown["result"]["id"], id);
    assert_eq!(shown["result"]["revision"].as_str().unwrap().len(), 64);
    let reconcile = ["review", "draft", "reconcile", "--review-draft-id", id];
    let json_output = invoke(&fixture, &reconcile, true);
    assert!(json_output.stderr.is_empty());
    assert_eq!(json_output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(reply["command"], "review.draft.reconcile");
    assert_eq!(reply["result"]["outcomes"], json!([]));
    let human = invoke(&fixture, &reconcile, false);
    assert_eq!(human.status.code(), Some(0));
    assert!(human.stderr.is_empty());

    transition_draft(
        &data_dir,
        &draft_id,
        store::OutboxState::Queued,
        store::OutboxState::Uncertain,
        2,
    );

    let reopen = ["review", "draft", "reopen", "--review-draft-id", id];
    let human = invoke(&fixture, &reopen, false);
    assert_eq!(human.status.code(), Some(0));
    assert_eq!(human.stdout, b"review draft reopened\n".to_vec());

    transition_draft(
        &data_dir,
        &draft_id,
        store::OutboxState::Queued,
        store::OutboxState::Uncertain,
        3,
    );
    let json_output = invoke(&fixture, &reopen, true);
    assert_eq!(json_output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(reply["command"], "review.draft.reopen");
    assert_eq!(reply["result"], true);
    transition_draft(
        &data_dir,
        &draft_id,
        store::OutboxState::Queued,
        store::OutboxState::Uncertain,
        4,
    );
    let confirm = ["review", "draft", "confirm", "--review-draft-id", id];
    let human = invoke(&fixture, &confirm, false);
    assert_eq!(human.status.code(), Some(0));
    assert_eq!(human.stdout, b"review draft submission confirmed\n".to_vec());

    transition_draft(
        &data_dir,
        &draft_id,
        store::OutboxState::Sent,
        store::OutboxState::Uncertain,
        5,
    );
    let json_output = invoke(&fixture, &confirm, true);
    assert_eq!(json_output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(reply["command"], "review.draft.confirm");
    assert_eq!(reply["result"], true);
    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let saved = runtime.block_on(sql.find_review_draft(draft_id.clone())).unwrap().unwrap();
    assert_eq!(saved.state, store::OutboxState::Sent);
    drop(runtime);
    drop(sql);
    transition_draft(
        &data_dir,
        &draft_id,
        store::OutboxState::Sent,
        store::OutboxState::Sending,
        6,
    );

    let discarded =
        invoke(&fixture, &["review", "draft", "discard", "--review-draft-id", id], true);
    assert_eq!(discarded.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&discarded.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "review.draft.discard");
    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let discarded_draft = runtime.block_on(sql.find_review_draft(draft_id)).unwrap().unwrap();
    assert_eq!(
        discarded_draft.state,
        store::OutboxState::Conflict(store::OutboxConflictReason::Discarded)
    );
}

#[tokio::test]
async fn a_shown_review_names_agent_runs_as_not_available_for_an_unreadable_repository() {
    let data = tempfile::tempdir().expect("data directory");
    let sql = store::open_peer_sql_store(data.path()).expect("SQL store");
    let unreadable = tempfile::tempdir().expect("directory without a repository");
    let page = json!({"items": [], "nextCursor": null});
    let checks = json!({"items": [], "nextCursor": null, "diagnostics": []});
    let detail = serde_json::from_value(json!({
        "request": {
            "id": "7", "number": 7, "title": "change", "body": "", "state": "open",
            "draft": false, "author": "octo", "sourceBranch": "feature",
            "targetBranch": "main", "headOid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "baseOid": null, "changedFiles": null, "commitCount": null, "fromFork": false,
            "webUrl": "https://example.invalid/pull/7", "updatedAt": "2026-10-03T12:00:00Z"
        },
        "files": page,
        "comments": {"items": [], "pendingReview": null, "nextCursor": null},
        "checks": checks,
        "statuses": checks,
        "actions": [],
        "diagnostics": []
    }))
    .expect("review detail");

    let output = shown_review(detail, Some((&sql, unreadable.path(), false)))
        .await
        .expect("the review is shown");

    assert!(output.result["agentRunsUnavailable"].as_str().is_some_and(|why| !why.is_empty()));
    assert_eq!(output.result["request"]["number"], 7);
    assert!(output.text.contains("agent runs not available\t"), "{}", output.text);
}

struct PendingReview {
    fixture: common::Fixture,
    data_dir: std::path::PathBuf,
    draft: store::ReviewDraftRecord,
    comment: store::DraftCommentRecord,
}

fn pending_review() -> PendingReview {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://github.com/owner/repo.git").unwrap();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let profile = common::github_profile("github|https://api.github.com:443|1", "1", "tester");
    store::put_provider_profile(&sql, &profile).unwrap();
    let scope = gitvane_core::provider_commands::profile_scope(&profile).unwrap();
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&scope)
        .reference()
        .unwrap();
    let oid = store::CommitOid::parse(&fixture.head.to_string()).unwrap();
    let common_dir = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    let local_id = store::RecordId::generate().unwrap();
    let pull_request_id = store::RecordId::generate().unwrap();
    let draft = store::ReviewDraftRecord {
        id: store::RecordId::generate().unwrap(),
        pull_request_id: pull_request_id.clone(),
        local_repository_id: local_id.clone(),
        worktree_id: None,
        base_oid: oid.clone(),
        head_oid: oid.clone(),
        state: store::OutboxState::Queued,
        verdict: store::ReviewDraftVerdict::Commented,
        body: "summary text".to_owned(),
        updated_at: 1,
    };
    let comment = store::DraftCommentRecord {
        id: store::RecordId::generate().unwrap(),
        review_draft_id: draft.id.clone(),
        path: store::RepoRelativePath::parse("tracked.txt").unwrap(),
        side: store::DiffSide::Modified,
        line_start: 1,
        line_end: 1,
        context_hash: "0".repeat(64),
        body: "first line\nsecond line".to_owned(),
        anchor_head_oid: oid.clone(),
        updated_at: 1,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let registered = sql
            .register_pull_request_cache(store::PullRequestCacheRegistration {
                credential_reference: store::CredentialReference::parse(&reference).unwrap(),
                login: Some("tester".to_owned()),
                ..common::github_cache_registration("1", "42", "owner/repo")
            })
            .await
            .unwrap();
        sql.seed_repository(store::RepositoryRecord {
            id: local_id,
            canonical_git_dir: store::LocalDirectoryPath::parse(common_dir.to_str().unwrap())
                .unwrap(),
            display_name: "fixture".to_owned(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .unwrap();
        sql.upsert_pull_request(store::PullRequestRecord {
            id: pull_request_id,
            provider_repository_id: registered.repository.id,
            remote_pull_request_id: "7".to_owned(),
            number: 7,
            title: "fixture review".to_owned(),
            state: store::PullRequestState::Open,
            head_oid: oid.clone(),
            fetched_at: 1,
            base_oid: Some(oid),
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),
            display: Default::default(),
        })
        .await
        .unwrap();
        sql.save_review_draft(draft.clone(), vec![comment.clone()], None).await.unwrap();
    });
    drop(runtime);
    drop(sql);
    PendingReview { fixture, data_dir, draft, comment }
}

#[test]
fn gv_review_submit_lists_the_draft_and_refuses_the_token_of_an_older_listing() {
    let review = pending_review();
    let payload = json!({
        "reviewDraftId": review.draft.id.as_str(),
        "repository": {
            "connectionId": "github|https://api.github.com:443|1",
            "remoteId": "42",
            "fullPath": "owner/repo",
            "webUrl": "https://github.com/owner/repo",
            "canWrite": true
        },
        "number": 7
    })
    .to_string();
    let submit = ["review", "submit", "--payload", &payload];
    let show = ["review", "draft", "show", "--pull-request-id"];
    let shown = |review: &PendingReview| -> Value {
        let arguments = [&show[..], &[review.draft.pull_request_id.as_str()]].concat();
        let output = invoke(&review.fixture, &arguments, true);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
    };
    let before = shown(&review);

    let listed = invoke(&review.fixture, &submit, true);
    assert_eq!(listed.status.code(), Some(0), "{}", String::from_utf8_lossy(&listed.stdout));
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(listed["command"], "review.submit-preview");
    assert_eq!(listed["result"]["verdict"], "commented");
    assert_eq!(listed["result"]["body"], "summary text");
    assert_eq!(listed["result"]["comments"].as_array().unwrap().len(), 1);
    assert_eq!(listed["result"]["comments"][0]["path"], "tracked.txt");
    assert_eq!(listed["result"]["comments"][0]["text"], "first line\nsecond line");
    assert_eq!(shown(&review), before);

    let sql = store::open_peer_sql_store(&review.data_dir).unwrap();
    let edited = store::DraftCommentRecord { body: "changed".to_owned(), ..review.comment.clone() };
    let revision = before["revision"].as_str().unwrap().to_owned();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(sql.save_review_draft(review.draft.clone(), vec![edited], Some(revision)))
        .unwrap();
    drop(sql);

    let token = listed["result"]["confirmationToken"].as_str().unwrap().to_owned();
    let confirm = [&submit[..], &["--confirm", &token]].concat();
    let refused = invoke(&review.fixture, &confirm, true);
    assert_eq!(refused.status.code(), Some(2));
    let refused: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert!(refused["message"].as_str().unwrap().contains("another submission"), "{refused}");
    assert_eq!(shown(&review)["state"], before["state"]);
}
