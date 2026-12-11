use crate::common;

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use clap::{CommandFactory, Parser};
use gitvane_cli::Cli;
use gitvane_cli::commands::pr::{
    bind_review_tab_repository, forward_link_output, resolve_local_forward_link,
};
use gitvane_cli::commands::review_provider::submit_confirmed;
use gitvane_core::provider_commands::{
    ProviderCommandConnection, ProviderCommandSource, ProviderFuture,
};
use gitvane_core::repository_provider_links::{
    RepositoryLinkDiscovery, ReviewFuture, ReviewTabRepositoryAdmission,
    link_review_tab_repository_impl, repository_link_discovery, resolve_review_tab_repository_impl,
};
use gitvane_core::review_drafts::ConnectedAccountIdentity;
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{
    ChangeRequest, JobLog, RepositoryPermissions, RepositorySummary, ReviewVerdict,
};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind as DomainProviderKind,
    RemoteRepositoryId, RepositoryIdentity, RepositoryLocator,
};
use providers::token_scope::TokenWriteAccess;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{Page, PageCursor};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::provider::{
    ProviderCheckPage, ProviderCommentPage, ProviderFilePage, ProviderIssue, ProviderIssueState,
    ProviderKind, ProviderPullRequestAction, ProviderPullRequestActionReceipt, ProviderRepository,
    ProviderReviewAction, ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewSubmit,
};
use shared_types::review_draft_ipc::SubmitReviewDraftReceipt;
use shared_types::{
    ForwardRepositoryLinkOutcome, ForwardRepositoryLinkResolution, ReviewAnalysisScope,
    WorkspaceReview,
};

const EXPECTED_REVIEW_COMMANDS: usize = 34;
const LINK_LEASE_WAIT: Duration = Duration::from_millis(250);
const LINK_REMOTE: &str = "git@github.com:owner/repository.git";
const SUBMISSION_LINK_WAIT: Duration = Duration::from_millis(250);
const SUBMISSION_REMOTE: &str = "git@github.com:owner/first.git";
const SUBMISSION_REMOTE_ID: &str = "42";
const REASSIGNED_REMOTE_ID: &str = "43";
const SUBMISSION_ACCOUNT_ID: &str = "1";
const MISSING_WORKTREE_OPERATION: &str = "test_missing_review_tab_worktree";

async fn link_write_waits_for_repository_guard(resolve_account: bool) {
    let fixture = common::repository();
    fixture.repo.remote("origin", LINK_REMOTE).expect("matching remote");
    let sql = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("app-data")).expect("SQL store"),
    );
    let account_id = store::RecordId::generate().expect("account id");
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
    .expect("provider account stored");
    let provider_repository_id = store::RecordId::generate().expect("provider repository id");
    sql.upsert_provider_repository(store::ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: "repository".to_owned(),
        display_name: "repository".to_owned(),
        full_path: "owner/repository".to_owned(),
    })
    .await
    .expect("provider repository cached");
    let open = || {
        gitvane_cli::target::Local::open(
            fixture.path.clone(),
            fixture.path.clone(),
            fixture.path.clone(),
            false,
            false,
            None,
        )
        .expect("local checkout")
    };
    let blocker_local = open();
    let link_local = open();
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let blocker = tokio::spawn(async move {
        blocker_local
            .stack_mutation(
                workspace_runtime::jobs::MutationInterruption::Unsupported,
                move |_, _| -> shared_errors::Result<()> {
                    started.send(()).expect("lease acquired");
                    held.recv().expect("lease released");
                    Ok(())
                },
            )
            .await
            .is_ok()
    });
    ready.await.expect("CLI mutation started");
    let link_store = Arc::clone(&sql);
    let mut link = tokio::spawn(async move {
        if resolve_account {
            gitvane_cli::commands::pr::linked_account(&link_store, &link_local).await.is_ok()
        } else {
            gitvane_cli::commands::pr::resolve_local_forward_link(&link_local, &link_store)
                .await
                .is_ok()
        }
    });
    let blocked = tokio::time::timeout(LINK_LEASE_WAIT, &mut link).await.is_err();
    let unchanged = sql
        .find_repository_provider_link_by_provider_repository(provider_repository_id.clone())
        .await
        .expect("link lookup")
        .is_none();
    release.send(()).expect("release CLI mutation");
    assert!(blocker.await.expect("CLI blocker task"));
    let result = link.await.expect("link task");
    assert!(blocked, "link write crossed the repository guard");
    assert!(unchanged, "link wrote before the guard was released");
    assert_eq!(result, !resolve_account);
    assert!(
        sql.find_repository_provider_link_by_provider_repository(provider_repository_id)
            .await
            .expect("persisted link lookup")
            .is_some()
    );
}

#[tokio::test]
async fn gv_forward_link_waits_for_repository_submission_guard() {
    link_write_waits_for_repository_guard(false).await;
}

#[tokio::test]
async fn gv_account_resolution_waits_for_repository_submission_guard() {
    link_write_waits_for_repository_guard(true).await;
}

fn review_children(group: &str) -> BTreeSet<String> {
    let root = Cli::command();
    let review = root.find_subcommand("review").unwrap();
    review
        .find_subcommand(group)
        .unwrap()
        .get_subcommands()
        .map(|child| child.get_name().to_owned())
        .collect()
}

#[test]
fn review_command_tree_covers_the_twenty_nine_ipc_operations() {
    let expected: [(&str, &[&str]); 4] = [
        (
            "provider",
            &[
                "show",
                "timeline",
                "page",
                "submit",
                "reply",
                "resolve",
                "unresolve",
                "edit",
                "delete",
                "react",
                "thread",
                "conversation",
                "pending-start",
                "pending-submit",
                "dismiss",
                "minimize",
                "job-log",
            ],
        ),
        ("analysis", &["start", "resolve", "manifest", "page", "rank", "file-diff", "progress"]),
        ("mark", &["set", "clear", "list"]),
        (
            "draft",
            &[
                "delete-comment",
                "discard",
                "confirm",
                "reopen",
                "anchor-hash",
                "reconcile",
                "reconcile-submission",
            ],
        ),
    ];
    assert_eq!(
        expected.iter().map(|(_, names)| names.len()).sum::<usize>(),
        EXPECTED_REVIEW_COMMANDS
    );
    let mut actual = 0;
    for (group, names) in expected {
        let children = review_children(group);
        let expected: BTreeSet<_> = names.iter().map(|name| (*name).to_owned()).collect();
        assert_eq!(children.len(), expected.len(), "review {group}");
        assert_eq!(children, expected, "review {group}");
        actual += children.len();
    }
    assert_eq!(actual, EXPECTED_REVIEW_COMMANDS);
    assert!(Cli::try_parse_from(["gv", "review", "provider", "submit", "--payload", "{}"]).is_ok());
    assert!(
        Cli::try_parse_from([
            "gv",
            "review",
            "draft",
            "delete-comment",
            "--review-draft-id",
            "draft",
            "--comment-id",
            "comment"
        ])
        .is_ok()
    );
}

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

#[test]
fn gv_review_peer_reopens_immediately_while_gui_owner_holds_lock() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let owner = store::open_app_sql_store(&data_dir).unwrap();
    let output =
        invoke(&fixture, &["review", "draft", "reconcile", "--review-draft-id", "missing"], true);
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_NOT_FOUND)));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "record_not_found");
    assert_eq!(reply["class"], "not_found");
    assert!(reply.get("result").is_none());
    let discard =
        invoke(&fixture, &["review", "draft", "discard", "--review-draft-id", "missing"], true);
    assert_eq!(discard.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_NOT_FOUND)));
    let discard_reply: Value = serde_json::from_slice(&discard.stdout).unwrap();
    assert_eq!(discard_reply["code"], "record_not_found");
    drop(store::open_peer_sql_store(&data_dir).unwrap());
    assert!(matches!(
        store::open_app_sql_store(&data_dir),
        Err(Error::AgentBus { reason: shared_errors::AgentBusRejection::GuiOwnerBusy })
    ));
    tokio::runtime::Runtime::new().unwrap().block_on(owner.close()).unwrap();
    drop(owner);
    #[cfg(unix)]
    assert!(common::gui_owner_lock_is_free(&data_dir));
    drop(store::open_app_sql_store(&data_dir).unwrap());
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
fn provider_review_read_resolves_a_provider_account_without_a_linked_checkout() {
    let fixture = common::repository();
    let repository = json!({
        "connectionId": "missing",
        "remoteId": "missing",
        "fullPath": "owner/repository",
        "webUrl": "https://example.invalid/owner/repository",
        "canWrite": false
    })
    .to_string();
    let output = invoke(
        &fixture,
        &["review", "provider", "show", "--repository", &repository, "--number", "1"],
        true,
    );
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "validation");
    assert_eq!(reply["class"], "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("Provider account"));
    assert!(reply.get("result").is_none());
}

#[test]
fn provider_review_read_without_a_checkout_reaches_the_account_resolver() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let owner = store::open_app_sql_store(&data_dir).unwrap();
    crate::common::close_gui_owner(&owner, &data_dir);
    drop(owner);
    let repository = json!({
        "connectionId": "missing",
        "remoteId": "42",
        "fullPath": "owner/repository",
        "webUrl": "https://example.invalid/owner/repository",
        "canWrite": false
    })
    .to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(fixture.temp.path())
        .args([
            "review",
            "provider",
            "show",
            "--repository",
            &repository,
            "--number",
            "1",
            "--json",
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(reply["message"].as_str().unwrap().contains("Provider account"));
}

#[test]
fn provider_review_human_summary_exposes_partial_page_diagnostics() {
    // see NGG-1935
    let detail: ProviderReviewDetail = serde_json::from_value(json!({
        "request": {
            "id": "review", "number": 7, "title": "Review title", "body": "",
            "state": "open", "draft": false, "author": "tester",
            "sourceBranch": "topic", "targetBranch": "main",
            "headOid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "baseOid": null,
            "changedFiles": null, "fromFork": false,
            "webUrl": "https://example.invalid/review/7", "updatedAt": "2026-10-07"
        },
        "files": {"items": [], "nextCursor": "next"},
        "comments": {"items": [], "nextCursor": null},
        "checks": {"items": [], "nextCursor": null, "diagnostics": []},
        "statuses": {"items": [], "nextCursor": null, "diagnostics": []},
        "actions": ["comment"],
        "diagnostics": [{"kind": "files", "message": "files timed out"}]
    }))
    .unwrap();
    let summary = gitvane_cli::views::provider_review(&detail).expect("provider review summary");
    assert!(summary.contains("files\t0"));
    assert!(summary.contains("more\tfiles"));
    assert!(summary.contains("warning\tfiles timed out"));
}

#[test]
fn mark_request_reports_the_invalid_json_field() {
    let fixture = common::repository();
    let output =
        invoke(&fixture, &["review", "mark", "set", "--payload", r#"{"review":42}"#], true);
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "validation");
    assert!(reply["message"].as_str().unwrap().contains("review"));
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

#[test]
fn gv_reconcile_submission_rejects_an_invalid_payload_before_any_provider_call() {
    let fixture = common::repository();
    let cases: &[&str] = &["{}", "not-json", "[]"];
    let mut rejected = 0usize;
    for payload in cases {
        let output = invoke(
            &fixture,
            &["review", "draft", "reconcile-submission", "--payload", payload],
            true,
        );
        assert!(output.stderr.is_empty(), "{payload}");
        assert_eq!(
            output.status.code(),
            Some(i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT)),
            "{payload}"
        );
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["status"], "failure", "{payload}");
        assert!(reply.get("result").is_none(), "{payload}");
        rejected += 1;
    }
    assert_eq!(rejected, cases.len());
    assert!(rejected > 1);
}

#[test]
fn draft_lifecycle_commands_return_typed_refusals_for_missing_records() {
    let fixture = common::repository();
    let cases: &[&[&str]] = &[
        &["review", "draft", "confirm", "--review-draft-id", "missing"],
        &["review", "draft", "reopen", "--review-draft-id", "missing"],
        &["review", "draft", "reconcile", "--review-draft-id", "missing"],
        &[
            "review",
            "draft",
            "delete-comment",
            "--review-draft-id",
            "missing",
            "--comment-id",
            "missing",
        ],
    ];
    assert_eq!(cases.len(), 4);
    for arguments in cases {
        let output = invoke(&fixture, arguments, true);
        assert!(output.stderr.is_empty(), "{arguments:?}");
        assert_ne!(output.status.code(), Some(0), "{arguments:?}");
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["status"], "failure", "{arguments:?}");
        assert!(reply.get("result").is_none(), "{arguments:?}");
    }
}

#[test]
fn anchor_hash_uses_the_selected_checkout_and_returns_human_and_json() {
    let fixture = common::repository();
    let head = fixture.head.to_string();
    let payload = json!({
        "repoPath": "/unavailable/review-checkout",
        "filePath": common::TRACKED,
        "side": "new",
        "lineStart": 1,
        "lineEnd": 1,
        "baseOid": head,
        "headOid": head
    })
    .to_string();
    let arguments = ["review", "draft", "anchor-hash", "--payload", &payload];
    let json_output = invoke(&fixture, &arguments, true);
    assert!(json_output.stderr.is_empty());
    assert_eq!(json_output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(reply["command"], "review.draft.anchor-hash");
    let hash = reply["result"].as_str().unwrap();
    assert_eq!(hash.len(), 64);
    assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));

    let human_output = invoke(&fixture, &arguments, false);
    assert_eq!(human_output.status.code(), Some(0));
    assert!(human_output.stderr.is_empty());
    assert_eq!(human_output.stdout, format!("{hash}\n").as_bytes());
}

#[test]
fn empty_inbox_ranking_has_typed_json_and_empty_human_output() {
    let fixture = common::repository();
    let json_output = invoke(&fixture, &["review", "analysis", "rank"], true);
    assert!(json_output.stderr.is_empty());
    assert_eq!(json_output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(reply["result"]["rows"], json!([]));
    assert_eq!(reply["result"]["accounts"], json!([]));
    let human_output = invoke(&fixture, &["review", "analysis", "rank"], false);
    assert_eq!(human_output.status.code(), Some(0));
    assert!(human_output.stderr.is_empty());
    assert!(human_output.stdout.is_empty());
}

#[test]
fn review_analysis_refuses_an_uncached_review_without_a_result() {
    let fixture = common::repository();
    let review = serde_json::to_string(&WorkspaceReview {
        connection_id: "missing".to_owned(),
        remote_id: "missing".to_owned(),
        full_path: "missing/repository".to_owned(),
        number: 1,
    })
    .unwrap();
    for operation in ["start", "resolve", "manifest", "page", "progress"] {
        let mut arguments = vec!["review", "analysis", operation, "--review", &review];
        if operation == "page" {
            arguments.extend(["--ordinal", "0"]);
        }
        if operation == "progress" {
            arguments.extend(["--head-oid", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]);
        }
        let output = invoke(&fixture, &arguments, true);
        assert!(output.stderr.is_empty(), "{operation}");
        assert_ne!(output.status.code(), Some(0), "{operation}");
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["status"], "failure", "{operation}");
        assert!(reply.get("result").is_none(), "{operation}");
    }
}

#[test]
fn review_file_diff_refuses_an_unregistered_account_without_a_result() {
    let fixture = common::repository();
    let scope = serde_json::to_string(&ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: "missing".to_owned(),
        provider_repository_id: "missing".to_owned(),
        pull_request_id: "missing".to_owned(),
        base_oid: fixture.head.to_string(),
        head_oid: fixture.head.to_string(),
    })
    .unwrap();
    let output = invoke(
        &fixture,
        &["review", "analysis", "file-diff", "--scope", &scope, "--file-id", "file"],
        true,
    );
    assert!(output.stderr.is_empty());
    assert_ne!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "failure");
    assert!(reply.get("result").is_none());
}

#[test]
fn review_file_diff_without_a_checkout_reaches_the_shared_review_resolver() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let owner = store::open_app_sql_store(&data_dir).unwrap();
    crate::common::close_gui_owner(&owner, &data_dir);
    drop(owner);
    let missing_account_id = store::RecordId::generate().unwrap().as_str().to_owned();
    let missing_repository_id = store::RecordId::generate().unwrap().as_str().to_owned();
    let missing_pull_request_id = store::RecordId::generate().unwrap().as_str().to_owned();
    let scope = serde_json::to_string(&ReviewAnalysisScope {
        provider_kind: ProviderKind::GitHub,
        provider_account_id: missing_account_id,
        provider_repository_id: missing_repository_id,
        pull_request_id: missing_pull_request_id,
        base_oid: fixture.head.to_string(),
        head_oid: fixture.head.to_string(),
    })
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(fixture.temp.path())
        .args(["review", "analysis", "file-diff", "--scope", &scope, "--file-id", "file", "--json"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "validation");
    assert!(reply["message"].as_str().unwrap().contains("Provider account"));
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
            Ok(RepositorySummary {
                remote_id: RemoteRepositoryId::new(SUBMISSION_REMOTE_ID)?,
                full_path: locator.full_path(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: format!("https://github.com/{}", locator.full_path()),
            })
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
    sql.upsert_provider_repository(first.clone()).await.expect("first repository");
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

#[test]
fn gv_unavailable_forward_link_has_a_successful_typed_outcome() {
    let outcome = ForwardRepositoryLinkOutcome {
        resolution: ForwardRepositoryLinkResolution::Unavailable,
        unrecognized_remotes: Vec::new(),
        unconnected_hosts: Vec::new(),
    };
    let output = forward_link_output(&outcome).expect("CLI unavailable output");
    assert_eq!(output.result["resolution"]["kind"], "unavailable");
    assert_eq!(output.exit_code(), gitvane_cli::reply::EXIT_SUCCESS);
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
async fn gv_provider_submit_confirmed_receipt_keeps_the_zero_exit() {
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
    assert_eq!(source.submissions.load(Ordering::SeqCst), 1);
    assert_eq!(output.exit_code(), 0);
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
    fixture.sql.upsert_provider_repository(second.clone()).await.expect("second repository");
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

fn submission_identity() -> ConnectedAccountIdentity {
    ConnectedAccountIdentity {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("host"),
        origin: InstanceOrigin::parse("https://github.com").expect("origin"),
        remote_account_id: "fixture".to_owned(),
    }
}

struct MissingReviewTabAdmission;

impl ReviewTabRepositoryAdmission for MissingReviewTabAdmission {
    fn worktree(&self, git_dir: &std::path::Path) -> Result<Option<String>, Error> {
        Err(Error::Repo {
            operation: MISSING_WORKTREE_OPERATION,
            path: Some(git_dir.to_path_buf()),
            detail: "repository unavailable".to_owned(),
        })
    }

    fn discover(&self, _: String, _: String) -> ReviewFuture<'_, RepositoryLinkDiscovery, Error> {
        Box::pin(async { Err(Error::Validation { reason: "unexpected discovery".to_owned() }) })
    }

    fn persist<'a>(
        &'a self,
        _: &'a store::SqlStore,
        _: store::RepositoryRecord,
        _: store::ProviderRepositoryRecord,
        _: Option<store::RepositoryProviderLinkRecord>,
        _: gitvane_core::repository_provider_links::ProviderEndpoint,
        _: i64,
    ) -> ReviewFuture<'a, store::RepositoryProviderLinkOutcome, Error> {
        Box::pin(async { Err(Error::Validation { reason: "unexpected persistence".to_owned() }) })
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

#[tokio::test(flavor = "multi_thread")]
async fn gv_review_tab_cleanup_waits_for_provider_submission() {
    let LinkedSubmissionFixture { _repository, sql, local, link, provider_repository } =
        linked_submission_fixture().await;
    let (started, mut ready) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let source = Arc::new(FakeSubmissionSource {
        submissions: AtomicUsize::new(0),
        confirmed: true,
        blocker: Some(SubmissionBlocker { started, release: Arc::clone(&release) }),
    });
    let request = submission_request(&provider_repository);
    let submission_store = Arc::clone(&sql);
    let submission_link = link.clone();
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
    let cleanup_store = Arc::clone(&sql);
    let mut cleanup = tokio::spawn(async move {
        resolve_review_tab_repository_impl(
            &cleanup_store,
            &identity,
            "fixture",
            "42",
            MissingReviewTabAdmission,
        )
        .await
    });
    let blocked = tokio::time::timeout(SUBMISSION_LINK_WAIT, &mut cleanup).await.is_err();
    let retained = sql
        .find_repository_provider_link_by_provider_repository(link.provider_repository_id.clone())
        .await
        .expect("link lookup");
    release.notify_one();
    submission.await.expect("submission task").expect("submission succeeded");
    assert!(cleanup.await.expect("cleanup task").is_err());
    assert!(blocked, "review tab cleanup crossed provider submission");
    assert_eq!(retained, Some(link.clone()));
    assert!(
        sql.find_repository_provider_link_by_provider_repository(link.provider_repository_id)
            .await
            .expect("removed link lookup")
            .is_none()
    );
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
        sql.upsert_repository(store::RepositoryRecord {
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
        sql.upsert_provider_repository(store::ProviderRepositoryRecord {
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
                pull_request_id,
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
        )
        .await
        .unwrap();
    });
    drop(runtime);
    drop(sql);

    let id = draft_id.as_str();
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

    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime
        .block_on(sql.transition_review_draft_state(
            draft_id.clone(),
            store::OutboxState::Queued,
            store::OutboxState::Uncertain,
            2,
        ))
        .unwrap();
    drop(runtime);
    drop(sql);

    let reopen = ["review", "draft", "reopen", "--review-draft-id", id];
    let human = invoke(&fixture, &reopen, false);
    assert_eq!(human.status.code(), Some(0));
    assert_eq!(human.stdout, b"review draft reopened\n".to_vec());

    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime
        .block_on(sql.transition_review_draft_state(
            draft_id.clone(),
            store::OutboxState::Queued,
            store::OutboxState::Uncertain,
            3,
        ))
        .unwrap();
    drop(runtime);
    drop(sql);
    let json_output = invoke(&fixture, &reopen, true);
    assert_eq!(json_output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(reply["command"], "review.draft.reopen");
    assert_eq!(reply["result"], true);
    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime
        .block_on(sql.transition_review_draft_state(
            draft_id.clone(),
            store::OutboxState::Queued,
            store::OutboxState::Uncertain,
            4,
        ))
        .unwrap();
    drop(runtime);
    drop(sql);
    let confirm = ["review", "draft", "confirm", "--review-draft-id", id];
    let human = invoke(&fixture, &confirm, false);
    assert_eq!(human.status.code(), Some(0));
    assert_eq!(human.stdout, b"review draft submission confirmed\n".to_vec());

    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime
        .block_on(sql.transition_review_draft_state(
            draft_id.clone(),
            store::OutboxState::Sent,
            store::OutboxState::Uncertain,
            5,
        ))
        .unwrap();
    drop(runtime);
    drop(sql);
    let json_output = invoke(&fixture, &confirm, true);
    assert_eq!(json_output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(reply["command"], "review.draft.confirm");
    assert_eq!(reply["result"], true);
    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let saved = runtime.block_on(sql.find_review_draft(draft_id.clone())).unwrap().unwrap();
    assert_eq!(saved.state, store::OutboxState::Sent);
    runtime
        .block_on(sql.transition_review_draft_state(
            draft_id.clone(),
            store::OutboxState::Sent,
            store::OutboxState::Sending,
            6,
        ))
        .unwrap();
    drop(runtime);
    drop(sql);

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
