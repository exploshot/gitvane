use crate::common;

use diesel::deserialize::QueryableByName;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::future::Future;
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use workspace_runtime::local_agent_review::LocalReviewer;

const REVIEW_ID: &str = "quality";
const THREAD_ID: &str = "quality-thread";
const COMMENT_ID: &str = "quality-comment";
const CHECK_NAME: &str = "fixture-check";
const CHECK_PROGRAM: &str = "sh";
const CHECK_PROGRAM_PATH: &str = "/bin/sh";
const CHECK_SCRIPT: &str = "true";
const EXPECTED_CHECK_RESULTS: usize = 1;
const EXPECTED_REVIEW_LAUNCHES: usize = 1;
const SECOND_CONTENT: &str = "two\n";
const THIRD_CONTENT: &str = "three\n";
const FAKE_REVIEW: &str = r#"{"dependencyAudit":"No manifest changed.","apiAudit":"Changed tracked line.","suggestions":[{"filePath":"tracked.txt","side":"new","line":1,"body":"Check this change.","replacement":null}]}"#;
const FIXTURE_ADVISORY: &str = "GHSA-quality-fixture";
const FIXTURE_DIGEST_BYTE: &str = "a";
const FIXTURE_SUMMARY: &str = "fixture advisory";
const BASE_LOCKFILE: &str = "version = 3\n[[package]]\nname = 'fixture'\nversion = '1.0.0'\ndependencies = ['unicode-width']\n[[package]]\nname = 'unicode-width'\nversion = '0.2.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n";
const HEAD_LOCKFILE: &str = "version = 3\n[[package]]\nname = 'fixture'\nversion = '1.0.0'\ndependencies = ['unicode-width']\n[[package]]\nname = 'unicode-width'\nversion = '0.3.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n";
const FIXTURE_FIXED_VERSION: &str = "0.3.0";
const GUEST_KERNEL: &[u8] = b"review-fixture-kernel";
const GUEST_DISK: &[u8] = b"review-fixture-rootfs";
const MODEL_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000001541";
const REVIEW_MODEL_ID: &str = "gpt-4.1-mini";
const GUEST_PROGRAM: &str = "codex";
const RESOURCE_DIR_ENV: &str = "GITVANE_RESOURCE_DIR";
const EXPECTED_UNAVAILABLE_SANDBOX_REVIEW_RUNS: i64 = 0;
const EXPECTED_AVAILABLE_SANDBOX_REVIEW_RUNS: i64 = 1;
const CHECK_TIMEOUT_SECONDS: u64 = 5;
const CHECK_SESSION_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHECK_EXIT_SEQUENCE: u64 = 1;
const CHECK_EXIT_CODE: i32 = 0;
const SETTLEMENT_LOCK_WAIT: Duration = Duration::from_secs(1);
const OVERSIZED_REPORT_CONTENT_BYTES: usize = 64 * 1024;
const OVERSIZED_REVIEW_LINE_COUNT: usize = 4 * 1024;
const REVIEW_HUMAN_REPORT_LIMIT_BYTES: usize = 32_768;
const DEPENDENCY_HUMAN_REPORT_LIMIT_BYTES: usize = 160 * 256;
const HUMAN_REPORT_TRUNCATION_NOTICE: &str =
    "[report truncated; use --json to inspect the structured result]";

#[derive(QueryableByName)]
struct RunCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

struct FakeReviewer;

struct AdmittedReviewer {
    launches: AtomicUsize,
}

impl LocalReviewer for AdmittedReviewer {
    fn review<'a>(
        &'a self,
        request: shared_types::agent_runtime::AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<Option<String>>> + Send + 'a>> {
        assert_eq!(request.kind, shared_types::agent_runtime::RunKind::Reviewer);
        assert_eq!(
            request.required_isolation,
            shared_types::agent_runtime::IsolationClass::MicroVm
        );
        self.launches.fetch_add(1, Ordering::AcqRel);
        Box::pin(async { Ok(Some(FAKE_REVIEW.to_owned())) })
    }
}

struct AdmittedCheckGuest;
struct AdmittedCheckBackend;
struct AdmittedCheckSession;

fn check_session_id() -> shared_errors::MicroVmSessionId {
    shared_errors::MicroVmSessionId::try_from(CHECK_SESSION_ID.to_owned())
        .expect("check session ID")
}

fn check_teardown() -> shared_types::microvm::TeardownReport {
    shared_types::microvm::TeardownReport {
        session_id: check_session_id(),
        scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    }
}

impl agents::ContainedWorkerBackend for AdmittedCheckBackend {
    fn preflight(&self, _task: &agents::GuestTask) -> shared_errors::WorkerResult<()> {
        Ok(())
    }

    fn session_id(&self) -> shared_errors::Result<shared_errors::MicroVmSessionId> {
        Ok(check_session_id())
    }

    fn start(
        &self,
        _id: shared_errors::MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> agents::ContainedFuture<'_, Box<dyn agents::ContainedWorkerSession>> {
        Box::pin(async {
            Ok(Box::new(AdmittedCheckSession) as Box<dyn agents::ContainedWorkerSession>)
        })
    }

    fn stop_start(
        &self,
        _id: shared_errors::MicroVmSessionId,
    ) -> agents::ContainedFuture<'_, shared_types::microvm::TeardownReport> {
        Box::pin(async { Ok(check_teardown()) })
    }

    fn force_stop(&self, _id: &shared_errors::MicroVmSessionId) -> shared_errors::Result<()> {
        Ok(())
    }
}

impl agents::ContainedWorkerSession for AdmittedCheckSession {
    fn session_id(&self) -> shared_errors::MicroVmSessionId {
        check_session_id()
    }

    fn acknowledge(&mut self, _task: &agents::GuestTask) -> agents::ContainedFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn next_event(
        &mut self,
    ) -> agents::ContainedFuture<'_, Option<shared_types::microvm::SessionEvent>> {
        Box::pin(async {
            Ok(Some(shared_types::microvm::SessionEvent::Exited {
                sequence: CHECK_EXIT_SEQUENCE,
                outcome: shared_types::microvm::GuestExit::Code { code: CHECK_EXIT_CODE },
            }))
        })
    }

    fn stop(&mut self) -> agents::ContainedFuture<'_, shared_types::microvm::TeardownReport> {
        Box::pin(async { Ok(check_teardown()) })
    }
}

impl workspace_runtime::local_checks::LocalCheckGuest for AdmittedCheckGuest {
    fn program_path(&self, program: &str) -> Option<PathBuf> {
        (program == CHECK_PROGRAM).then(|| PathBuf::from(CHECK_PROGRAM_PATH))
    }

    fn backend(
        &self,
        _worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn agents::ContainedWorkerBackend>, shared_errors::Error> {
        Ok(Arc::new(AdmittedCheckBackend))
    }
}

#[cfg(unix)]
struct ReplacingReviewer {
    path: PathBuf,
    parked: PathBuf,
}

#[cfg(unix)]
struct CancellationFailureReviewer {
    replacement: Option<ReplacingReviewer>,
    run_id: Mutex<Option<shared_types::agent_runtime::AgentRunId>>,
    cleanup_failure: bool,
}

#[cfg(unix)]
impl LocalReviewer for CancellationFailureReviewer {
    fn review<'a>(
        &'a self,
        request: shared_types::agent_runtime::AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move {
            *self.run_id.lock().expect("run ID") = Some(request.run_id);
            let run_id = request.run_id.to_hex();
            if let Some(replacement) = &self.replacement {
                replacement.review(request).await?;
            }
            let error = shared_errors::Error::AgentRun {
                reason: shared_errors::AgentRunError::StopUnconfirmed { run_id },
            };
            Err(if self.cleanup_failure {
                error.with_cleanup(shared_errors::Error::AgentRun {
                    reason: shared_errors::AgentRunError::Persistence,
                })
            } else {
                error
            })
        })
    }
}

impl LocalReviewer for FakeReviewer {
    fn review<'a>(
        &'a self,
        _request: shared_types::agent_runtime::AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<Option<String>>> + Send + 'a>> {
        Box::pin(async { Ok(Some(FAKE_REVIEW.to_owned())) })
    }
}

#[cfg(unix)]
impl LocalReviewer for ReplacingReviewer {
    fn review<'a>(
        &'a self,
        _request: shared_types::agent_runtime::AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move {
            std::fs::rename(&self.path, &self.parked).expect("park original repository");
            std::os::unix::fs::symlink(&self.parked, &self.path)
                .expect("replace original path with symlink");
            Ok(Some(FAKE_REVIEW.to_owned()))
        })
    }
}

#[cfg(unix)]
fn admitted_review_request(
    fixture: &common::Fixture,
) -> shared_types::local_agent_review::StartLocalAgentReviewRequest {
    let head = detached_commit(fixture, fixture.head, SECOND_CONTENT);
    let path = fixture.path.to_str().expect("repository path");
    let created = git_engine::create_local_pull_request(
        path,
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
            title: "admitted review".to_owned(),
            base: fixture.head.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create local review");
    let git_engine::CreateLocalPullRequestOutcome::Created(record) = created else {
        panic!("local review refused")
    };
    shared_types::local_agent_review::StartLocalAgentReviewRequest {
        repository_path: path.to_owned(),
        local_pull_request_id: shared_types::LocalPullRequestId::new(REVIEW_ID),
        expected_revision_oid: shared_types::LocalPullRequestRevisionOid::new(record.revision_oid),
    }
}

#[cfg(unix)]
fn local_target(fixture: &common::Fixture) -> gitvane_cli::target::Local {
    gitvane_cli::target::Local::open(
        fixture.path.clone(),
        fixture.path.clone(),
        fixture.path.clone(),
        false,
        false,
        None,
    )
    .expect("local target")
}

#[cfg(unix)]
fn replace_git_directory(fixture: &common::Fixture) {
    let replacement = common::repository();
    std::fs::rename(fixture.path.join(".git"), fixture.temp.path().join("parked.git"))
        .expect("park Git metadata");
    std::fs::rename(replacement.path.join(".git"), fixture.path.join(".git"))
        .expect("replace Git metadata");
}

#[cfg(unix)]
fn review_commands_for_repository(
    path: &Path,
    head: git2::Oid,
) -> Vec<(gitvane_cli::commands::review_local::LocalCommand, &'static str, &'static str)> {
    use gitvane_cli::commands::review_local::{CheckCommand, LocalCommand};

    let path = path.to_str().expect("repository path");
    let head = head.to_string();
    vec![
        (
            LocalCommand::Advance {
                request: request(json!({
                    "repository_path": path,
                    "id": REVIEW_ID,
                    "expected_revision_oid": head,
                    "head": {"kind": "Commit", "data": {"oid": head}},
                })),
            },
            "review.local.advance",
            "advance",
        ),
        (
            LocalCommand::Merge {
                request: request(json!({
                    "repository_path": path,
                    "id": REVIEW_ID,
                    "strategy": "merge",
                    "expected_head_oid": head,
                    "expected_base_oid": head,
                    "target_branch": "main",
                    "squash_message": null,
                })),
            },
            "review.local.merge",
            "merge",
        ),
        (
            LocalCommand::Diff {
                request: request(json!({
                    "repository_path": path,
                    "id": REVIEW_ID,
                    "expected_revision_oid": head,
                })),
            },
            "review.local.diff",
            "diff",
        ),
        (
            LocalCommand::ThreadResolve {
                request: request(json!({
                    "repositoryPath": path,
                    "localPullRequestId": REVIEW_ID,
                    "expectedRevisionOid": head,
                    "threadId": THREAD_ID,
                    "resolved": true,
                })),
            },
            "review.local.thread-resolve",
            "threadResolve",
        ),
        (
            LocalCommand::Check {
                command: CheckCommand::Run {
                    request: request(json!({
                        "repository_path": path,
                        "id": REVIEW_ID,
                        "expected_head_oid": head,
                    })),
                    resource_dir: None,
                },
            },
            "review.local.check.run",
            "checkRun",
        ),
    ]
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_commands_report_unavailable_after_open_repository_disappears() {
    let fixture = common::repository();
    let local = local_target(&fixture);
    let commands = review_commands_for_repository(&fixture.path, fixture.head);
    std::fs::rename(&fixture.path, fixture.temp.path().join("parked-repository"))
        .expect("park repository");
    let target = gitvane_cli::target::Target::Local(Box::new(local));
    for (command, expected_command, expected_operation) in commands {
        let output = gitvane_cli::commands::review_local::run(command, &target)
            .await
            .expect("typed unavailable outcome");
        assert_eq!(output.command, expected_command);
        assert_eq!(output.result["operation"], expected_operation);
        assert_eq!(output.result["data"]["kind"], "unavailable");
        assert_eq!(output.result["data"]["data"], "repositoryUnavailable");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_discards_result_when_repository_disappears_after_admission() {
    let fixture = common::repository();
    let local = local_target(&fixture);
    let admission = local.admission().expect("review admission");
    std::fs::rename(&fixture.path, fixture.temp.path().join("parked-repository"))
        .expect("park repository");
    let output = gitvane_cli::commands::review_local::output_admitted(
        &local,
        admission.as_ref(),
        "review.local.diff",
        "diff",
        Ok(json!({"stale": true})),
    )
    .expect("typed unavailable outcome");
    assert_eq!(output.result["data"]["kind"], "unavailable");
    assert_eq!(output.result["data"]["data"], "repositoryUnavailable");
    assert!(output.result["data"].get("stale").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_rejects_a_different_existing_repository_as_invalid_input() {
    use gitvane_cli::commands::review_local::{AgentReviewCommand, CheckCommand, LocalCommand};

    let fixture = common::repository();
    let other = common::repository();
    let local = local_target(&fixture);
    let path = other.path.to_str().expect("other repository path");
    let head = fixture.head.to_string();
    let commands = [
        LocalCommand::Check {
            command: CheckCommand::Latest {
                request: request(json!({
                    "repository_path": path,
                    "id": REVIEW_ID,
                    "head_oid": head,
                })),
            },
        },
        LocalCommand::Agent {
            command: AgentReviewCommand::Start {
                request: request(json!({
                    "repositoryPath": path,
                    "localPullRequestId": REVIEW_ID,
                    "expectedRevisionOid": head,
                })),
                resource_dir: None,
            },
        },
    ];
    let target = gitvane_cli::target::Target::Local(Box::new(local));
    for command in commands {
        let error = gitvane_cli::commands::review_local::run(command, &target)
            .await
            .expect_err("different repository must be invalid input");
        assert_eq!(error.code(), "validation");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_agent_review_saves_report_with_valid_admission() {
    let fixture = common::repository();
    let request = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    let store = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("review store"),
    );
    let outcome = gitvane_cli::commands::review_local::start_admitted_local_agent_review(
        &local,
        &FakeReviewer,
        Arc::clone(&store),
        request.clone(),
    )
    .await
    .expect("admitted review");
    assert!(matches!(
        outcome,
        shared_types::local_agent_review::LocalAgentReviewOutcome::Available(_)
    ));
    let saved = store::list_local_agent_reviews(
        store.as_ref(),
        request.repository_path,
        request.local_pull_request_id.as_str().to_owned(),
        0,
    )
    .await
    .expect("saved reports");
    assert_eq!(saved.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn local_agent_review_rejects_replaced_repository_before_preparation() {
    let fixture = common::repository();
    let replacement = common::repository();
    let request = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    let parked = fixture.temp.path().join("parked-repository");
    std::fs::rename(&fixture.path, &parked).expect("park original repository");
    std::fs::rename(&replacement.path, &fixture.path).expect("replace repository");
    let store = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("review store"),
    );
    let refusal = gitvane_cli::commands::review_local::start_admitted_local_agent_review(
        &local,
        &FakeReviewer,
        store,
        request,
    )
    .await
    .expect_err("replaced repository must lose its grant");
    assert_eq!(refusal.code(), "repository_not_in_session");
}

#[cfg(unix)]
#[tokio::test]
async fn local_agent_review_rejects_replaced_git_directory_before_preparation() {
    let fixture = common::repository();
    let request = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    replace_git_directory(&fixture);
    let store = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("review store"),
    );
    let refusal = gitvane_cli::commands::review_local::start_admitted_local_agent_review(
        &local,
        &FakeReviewer,
        store,
        request,
    )
    .await
    .expect_err("replaced Git metadata must lose its grant");
    assert_eq!(refusal.code(), "repository_not_in_session");
}

#[cfg(unix)]
#[tokio::test]
async fn local_agent_review_reports_unavailable_when_repository_path_disappears_before_start() {
    let fixture = common::repository();
    let request = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    std::fs::rename(&fixture.path, fixture.temp.path().join("parked-repository"))
        .expect("park original repository");
    let store = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("review store"),
    );
    let outcome = gitvane_cli::commands::review_local::start_admitted_local_agent_review(
        &local,
        &FakeReviewer,
        Arc::clone(&store),
        request.clone(),
    )
    .await
    .expect("typed unavailable review");
    assert!(matches!(
        outcome,
        shared_types::local_agent_review::LocalAgentReviewOutcome::Unavailable(
            shared_types::local_agent_review::LocalAgentReviewAvailability::RepositoryUnavailable
        )
    ));
    let saved = store::list_local_agent_reviews(
        store.as_ref(),
        request.repository_path,
        request.local_pull_request_id.as_str().to_owned(),
        0,
    )
    .await
    .expect("saved reports");
    assert!(saved.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_agent_start_command_reports_unavailable_when_open_repository_disappears() {
    let fixture = common::repository();
    let request = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    std::fs::rename(&fixture.path, fixture.temp.path().join("parked-repository"))
        .expect("park original repository");
    let command = gitvane_cli::commands::review_local::LocalCommand::Agent {
        command: gitvane_cli::commands::review_local::AgentReviewCommand::Start {
            request: serde_json::to_string(&request).expect("request JSON"),
            resource_dir: None,
        },
    };
    let output = gitvane_cli::commands::review_local::run(
        command,
        &gitvane_cli::target::Target::Local(Box::new(local)),
    )
    .await
    .expect("typed command outcome");
    assert_eq!(output.command, "review.local.agent.start");
    assert_eq!(output.result["operation"], "agentStart");
    assert_eq!(output.result["data"]["kind"], "unavailable");
    assert_eq!(output.result["data"]["data"], "repositoryUnavailable");
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_agent_list_distinguishes_repository_loss_from_replaced_git() {
    for replace_git in [false, true] {
        let fixture = common::repository();
        let request = admitted_review_request(&fixture);
        let local = local_target(&fixture);
        if replace_git {
            replace_git_directory(&fixture);
        } else {
            std::fs::rename(&fixture.path, fixture.temp.path().join("parked-repository"))
                .expect("park repository");
        }
        let command = gitvane_cli::commands::review_local::LocalCommand::Agent {
            command: gitvane_cli::commands::review_local::AgentReviewCommand::List {
                request: serde_json::to_string(
                    &shared_types::local_agent_review::ListLocalAgentReviewsRequest {
                        repository_path: request.repository_path,
                        local_pull_request_id: request.local_pull_request_id,
                    },
                )
                .expect("list request"),
            },
        };
        let result = gitvane_cli::commands::review_local::run(
            command,
            &gitvane_cli::target::Target::Local(Box::new(local)),
        )
        .await;
        if replace_git {
            assert_eq!(
                result.expect_err("replaced metadata must refuse list").code(),
                "repository_not_in_session"
            );
        } else {
            let output = result.expect("missing repository outcome");
            assert_eq!(output.result["data"]["kind"], "unavailable");
            assert_eq!(output.result["data"]["data"], "repositoryUnavailable");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_agent_settle_distinguishes_repository_loss_from_replaced_git() {
    for replace_git in [false, true] {
        let fixture = common::repository();
        let request = admitted_review_request(&fixture);
        let local = local_target(&fixture);
        if replace_git {
            replace_git_directory(&fixture);
        } else {
            std::fs::rename(&fixture.path, fixture.temp.path().join("parked-repository"))
                .expect("park repository");
        }
        let command = gitvane_cli::commands::review_local::LocalCommand::Agent {
            command: gitvane_cli::commands::review_local::AgentReviewCommand::Settle {
                request: serde_json::to_string(
                    &shared_types::local_agent_review::SettleLocalAgentSuggestionRequest {
                        repository_path: request.repository_path,
                        local_pull_request_id: request.local_pull_request_id,
                        expected_revision_oid: request.expected_revision_oid,
                        suggestion_id: "unavailable-suggestion".to_owned(),
                        accept: false,
                    },
                )
                .expect("settle request"),
            },
        };
        let result = gitvane_cli::commands::review_local::run(
            command,
            &gitvane_cli::target::Target::Local(Box::new(local)),
        )
        .await;
        if replace_git {
            assert_eq!(
                result.expect_err("replaced metadata must refuse settlement").code(),
                "repository_not_in_session"
            );
        } else {
            let output = result.expect("missing repository outcome");
            assert_eq!(output.result["data"]["kind"], "unavailable");
            assert_eq!(output.result["data"]["data"], "repositoryUnavailable");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_agent_settle_refuses_git_swap_during_settlement_before_mutation() {
    let fixture = common::repository();
    let start = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    let store = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("review store"),
    );
    let reviewed = workspace_runtime::local_agent_review::start_local_agent_review(
        &FakeReviewer,
        store.as_ref(),
        start.clone(),
    )
    .await
    .expect("saved review");
    let shared_types::local_agent_review::LocalAgentReviewOutcome::Available(report) = reviewed
    else {
        panic!("review unavailable")
    };
    assert_eq!(report.suggestions.len(), 1);
    let request = shared_types::local_agent_review::SettleLocalAgentSuggestionRequest {
        repository_path: start.repository_path,
        local_pull_request_id: start.local_pull_request_id,
        expected_revision_oid: report.source_revision_oid.clone(),
        suggestion_id: report.suggestions[0].id.clone(),
        accept: true,
    };
    let replacement_gitdir = fixture.temp.path().join("replacement.git");
    let copied = Command::new("cp")
        .arg("-R")
        .arg(fixture.path.join(".git"))
        .arg(&replacement_gitdir)
        .status()
        .expect("copy Git metadata");
    assert!(copied.success());
    let parked_gitdir = fixture.temp.path().join("parked.git");
    let live_gitdir = fixture.path.join(".git");
    let admission = local.scope().admit(local.path()).expect("settle admission");

    let refusal = gitvane_cli::commands::review_local::settle_admitted_local_agent_suggestion_with(
        &local,
        admission,
        Arc::clone(&store),
        request,
        move |store, repository_path, request| {
            std::fs::rename(&live_gitdir, &parked_gitdir).expect("park Git metadata");
            std::fs::rename(&replacement_gitdir, &live_gitdir).expect("swap Git metadata");
            gitvane_core::stack_journal::block_on(
                workspace_runtime::local_agent_review::settle_admitted_local_agent_suggestion(
                    store,
                    repository_path,
                    request,
                ),
            )
        },
    )
    .await
    .expect_err("Git replacement must refuse settlement");
    assert_eq!(refusal.code(), "repository_metadata_changed");
    let id = git_engine::LocalPullRequestId::parse(REVIEW_ID).expect("review ID");
    let reopened =
        git_engine::open_local_pull_request(fixture.path.to_str().expect("repository path"), &id)
            .expect("replacement review");
    let git_engine::OpenLocalPullRequestOutcome::Found(reopened) = reopened else {
        panic!("replacement review missing")
    };
    assert_eq!(reopened.revision_oid, report.source_revision_oid.as_str());
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_latest_check_distinguishes_repository_loss_from_replaced_git() {
    for replace_git in [false, true] {
        let fixture = common::repository();
        let local = local_target(&fixture);
        let request = shared_types::GetLatestLocalCheckRunRequest {
            repository_path: fixture.path.to_str().expect("repository path").to_owned(),
            id: shared_types::LocalPullRequestId::new(REVIEW_ID),
            head_oid: shared_types::LocalCommitOid::new(fixture.head.to_string()),
        };
        if replace_git {
            replace_git_directory(&fixture);
        } else {
            std::fs::rename(&fixture.path, fixture.temp.path().join("parked-repository"))
                .expect("park repository");
        }
        let command = gitvane_cli::commands::review_local::LocalCommand::Check {
            command: gitvane_cli::commands::review_local::CheckCommand::Latest {
                request: serde_json::to_string(&request).expect("latest request"),
            },
        };
        let result = gitvane_cli::commands::review_local::run(
            command,
            &gitvane_cli::target::Target::Local(Box::new(local)),
        )
        .await;
        if replace_git {
            assert_eq!(
                result.expect_err("replaced metadata must refuse latest check").code(),
                "repository_not_in_session"
            );
        } else {
            let output = result.expect("missing repository outcome");
            assert_eq!(output.result["data"]["kind"], "unavailable");
            assert_eq!(output.result["data"]["data"], "repositoryUnavailable");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_latest_check_rejects_stored_result_after_git_replacement() {
    let fixture = common::repository();
    let local = local_target(&fixture);
    let admission = local.admission().expect("read admission");
    let store =
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("local check store");
    let request = shared_types::GetLatestLocalCheckRunRequest {
        repository_path: fixture.path.to_str().expect("repository path").to_owned(),
        id: shared_types::LocalPullRequestId::new(REVIEW_ID),
        head_oid: shared_types::LocalCommitOid::new(fixture.head.to_string()),
    };
    store
        .record_local_check_run(
            shared_types::LocalRepositoryIdentity::new(
                admission.common().to_str().expect("common path"),
            ),
            request.id.clone(),
            shared_types::LocalCheckRun {
                head_oid: request.head_oid.clone(),
                started_at: 1,
                finished_at: 2,
                checks: vec![shared_types::LocalCheckResult {
                    name: CHECK_NAME.to_owned(),
                    status: shared_types::LocalCheckStatus::Passed,
                    output_excerpt: String::new(),
                }],
                verdict: shared_types::LocalCheckVerdict::Green,
            },
        )
        .await
        .expect("stored check run");
    replace_git_directory(&fixture);
    let outcome = gitvane_cli::commands::review_local::latest_admitted_local_check(
        &local,
        admission.as_ref(),
        &store,
        request.clone(),
    )
    .await
    .expect("typed latest outcome");
    assert!(matches!(
        outcome,
        gitvane_cli::commands::review_local::LatestCheckOutcome::Unavailable(
            shared_types::local_agent_review::LocalAgentReviewAvailability::RepositoryUnavailable
        )
    ));
    let stale = store
        .latest_local_check_run(
            shared_types::LocalRepositoryIdentity::new(
                admission.common().to_str().expect("common path"),
            ),
            request.id,
            request.head_oid,
        )
        .await
        .expect("stored check read");
    assert!(stale.is_some());
}

#[cfg(unix)]
#[tokio::test]
async fn dependency_analyze_refuses_git_replacement_after_target_selection() {
    let fixture = common::repository();
    let local = local_target(&fixture);
    replace_git_directory(&fixture);
    let scope = request(json!({
        "selectionId": "replaced-repository",
        "generation": 1,
        "headRevision": fixture.head.to_string(),
        "baseRevision": null,
        "ecosystems": ["cratesIo"],
    }));
    let result = gitvane_cli::commands::dependency::run(
        gitvane_cli::commands::dependency::DependencyCommand::Analyze { scope },
        &gitvane_cli::target::Target::Local(Box::new(local)),
        false,
    )
    .await;
    assert!(matches!(
        result,
        Err(gitvane_cli::reply::Failure::Local(
            shared_errors::Error::RepositoryNotInSession { .. }
        ))
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn local_agent_review_rejects_replaced_repository_before_completion() {
    let fixture = common::repository();
    let request = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    let store = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("review store"),
    );
    let reviewer = ReplacingReviewer {
        path: fixture.path.clone(),
        parked: fixture.temp.path().join("parked-repository"),
    };
    let outcome = gitvane_cli::commands::review_local::start_admitted_local_agent_review(
        &local,
        &reviewer,
        Arc::clone(&store),
        request.clone(),
    )
    .await
    .expect("typed unavailable review");
    assert!(matches!(
        outcome,
        shared_types::local_agent_review::LocalAgentReviewOutcome::Unavailable(
            shared_types::local_agent_review::LocalAgentReviewAvailability::RepositoryUnavailable
        )
    ));
    let saved = store::list_local_agent_reviews(
        store.as_ref(),
        request.repository_path,
        request.local_pull_request_id.as_str().to_owned(),
        0,
    )
    .await
    .expect("saved reports");
    assert!(saved.is_empty());
}

#[cfg(unix)]
async fn assert_review_cancellation_error_preserved(
    replace_repository: bool,
    cleanup_failure: bool,
) {
    let fixture = common::repository();
    let request = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    let store = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("review store"),
    );
    let reviewer = CancellationFailureReviewer {
        replacement: replace_repository.then(|| ReplacingReviewer {
            path: fixture.path.clone(),
            parked: fixture.temp.path().join("parked-repository"),
        }),
        run_id: Mutex::new(None),
        cleanup_failure,
    };
    let error = gitvane_cli::commands::review_local::start_admitted_local_agent_review(
        &local, &reviewer, store, request,
    )
    .await
    .expect_err("cancellation failure must survive admission checks");
    let submitted = reviewer.run_id.lock().expect("run ID").expect("submitted review");
    let gitvane_cli::reply::Failure::Local(source) = &error else {
        panic!("expected retained local cancellation error")
    };
    assert!(matches!(
        source.root_cause(),
        shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::StopUnconfirmed { run_id },
        } if run_id == &submitted.to_hex()
    ));
    assert_eq!(source.cleanup().is_some(), cleanup_failure);
    if let Some(cleanup) = source.cleanup() {
        assert!(matches!(
            cleanup,
            shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::Persistence }
        ));
    }
    assert_eq!(error.code(), source.root_cause().code());
    assert_eq!(error.message(), source.to_string());
}

#[cfg(unix)]
#[tokio::test]
async fn local_agent_review_preserves_cancellation_failure_with_run_id() {
    assert_review_cancellation_error_preserved(false, false).await;
    assert_review_cancellation_error_preserved(false, true).await;
}

#[cfg(unix)]
#[tokio::test]
async fn local_agent_review_preserves_cancellation_failure_after_repository_replacement() {
    assert_review_cancellation_error_preserved(true, false).await;
    assert_review_cancellation_error_preserved(true, true).await;
}

fn command(repo: &Path, data: &Path, args: &[&str], json_output: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repo).env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data);
    if json_output {
        command.arg("--json");
    }
    command.args(args).output().expect("gv invocation")
}

fn json_command(repo: &Path, data: &Path, args: &[&str]) -> (i32, Value) {
    let output = command(repo, data, args, true);
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("exit status"),
        serde_json::from_slice(&output.stdout).expect("JSON response"),
    )
}

fn settle_child(repo: &Path, data: &Path, request: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repo)
        .arg("--json")
        .args(["review", "local", "agent", "settle", "--request", request])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("settlement process")
}

fn detached_commit(fixture: &common::Fixture, parent: git2::Oid, content: &str) -> git2::Oid {
    std::fs::write(fixture.path.join(common::TRACKED), content).expect("fixture file");
    let mut index = fixture.repo.index().expect("index");
    index.add_path(Path::new(common::TRACKED)).expect("stage fixture");
    index.write().expect("write index");
    let tree = fixture.repo.find_tree(index.write_tree().expect("tree oid")).expect("tree");
    let parent = fixture.repo.find_commit(parent).expect("parent");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    fixture
        .repo
        .commit(None, &signature, &signature, "quality change", &tree, &[&parent])
        .expect("detached commit")
}

fn request(value: Value) -> String {
    serde_json::to_string(&value).expect("request JSON")
}

fn install_fixture_corpus(data: &Path) {
    let now =
        i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_millis())
            .expect("timestamp");
    let mut corpus = store::advisory::AdvisoryStore::open(data).expect("fixture corpus");
    corpus
        .replace_ecosystem(
            shared_types::Ecosystem::CratesIo,
            &FIXTURE_DIGEST_BYTE.repeat(shared_types::ADVISORY_BUNDLE_DIGEST_HEX_LENGTH),
            now,
            [Ok(store::advisory::AdvisoryPackage {
                name: "unicode-width".to_owned(),
                finding: shared_types::AdvisoryFinding {
                    identifier: shared_types::AdvisoryIdentifier {
                        primary: FIXTURE_ADVISORY.to_owned(),
                        aliases: Vec::new(),
                    },
                    affected_versions: Vec::new(),
                    affected_ranges: vec![shared_types::AdvisoryVersionRange {
                        kind: shared_types::AdvisoryRangeKind::Semver,
                        last_affected: None,
                        limit: None,
                        introduced: "0".to_owned(),
                        fixed: Some(FIXTURE_FIXED_VERSION.to_owned()),
                    }],
                    fixed_versions: vec![FIXTURE_FIXED_VERSION.to_owned()],
                    severity: shared_types::AdvisorySeverity::Unavailable,
                    summary: FIXTURE_SUMMARY.to_owned(),
                    links: Vec::new(),
                    source_licence: "CC0-1.0".to_owned(),
                    withdrawn: false,
                },
            })],
            &[],
        )
        .expect("install fixture advisory");
    let mut state =
        store::advisory::StateConnection::open(&data.join(store::SQL_DATABASE_FILE_NAME))
            .expect("fixture state");
    corpus.update_pointer(&mut state, now).expect("publish fixture corpus");
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn review_resources(root: &Path) -> std::path::PathBuf {
    let resource = root.join("resources");
    let guest = resource.join("guest-image");
    std::fs::create_dir_all(&guest).expect("guest directory");
    std::fs::write(guest.join("kernel"), GUEST_KERNEL).expect("kernel");
    std::fs::write(guest.join("rootfs.squashfs"), GUEST_DISK).expect("disk");
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
    let manifest = json!({
        "arch":arch,
        "kernelSha256":digest(GUEST_KERNEL),
        "kernelBytes":GUEST_KERNEL.len(),
        "rootfsSha256":digest(GUEST_DISK),
                "rootfsUncompressedBytes":GUEST_DISK.len(),
        "rootfsShippedBytes":GUEST_DISK.len(),
        "format":"squashfs",
        "layers":[
            {"name":"codex","version":"1","sha256":digest(GUEST_DISK),"uncompressedBytes":GUEST_DISK.len(),"shippedBytes":GUEST_DISK.len(),"mountPoint":"/run/gitvane/layers/codex","device":"/dev/vdc","format":"squashfs"},
            {"name":"claude-code","version":"1","sha256":digest(GUEST_DISK),"uncompressedBytes":GUEST_DISK.len(),"shippedBytes":GUEST_DISK.len(),"mountPoint":"/run/gitvane/layers/claude-code","device":"/dev/vdd","format":"squashfs"},
            {"name":"rust-toolchain","version":"1","sha256":digest(GUEST_DISK),"uncompressedBytes":GUEST_DISK.len(),"shippedBytes":GUEST_DISK.len(),"mountPoint":"/run/gitvane/layers/rust-toolchain","device":"/dev/vde","format":"squashfs"}
        ],
    });
    std::fs::write(guest.join("manifest.json"), request(manifest)).expect("manifest");
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let sidecars = resource.join("sidecars");
        std::fs::create_dir_all(&sidecars).expect("sidecars");
        for name in ["cloud-hypervisor", "virtiofsd"] {
            let path = sidecars.join(name);
            std::fs::write(&path, GUEST_KERNEL).expect("sidecar");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("sidecar permissions");
        }
        let sidecar_manifest = json!({
            "schemaVersion":1,
            "arch":arch,
            "binaries":[
                {"name":"cloud-hypervisor","version":"1.0.0","byteLength":GUEST_KERNEL.len(),"sha256":digest(GUEST_KERNEL)},
                {"name":"virtiofsd","version":"1.0.0","byteLength":GUEST_KERNEL.len(),"sha256":digest(GUEST_KERNEL)},
            ],
        });
        std::fs::write(sidecars.join("manifest.json"), request(sidecar_manifest))
            .expect("sidecar manifest");
    }
    resource
}

#[tokio::test]
async fn local_review_agent_without_guest_follows_host_isolation_availability() {
    let fixture = common::repository();
    assert!(!include_str!("../../workspace-runtime/src/guest_image_pins.txt").is_empty());
    let data = fixture.temp.path().join("review-data");
    let resource = review_resources(fixture.temp.path());
    assert!(!gitvane_core::agent_run_setup::guest_image_installed(&data).unwrap());
    let (code, snapshot) = json_command(&fixture.path, &data, &["agent", "model", "snapshot"]);
    assert_eq!(code, 0, "{snapshot}");
    let revision = snapshot["result"]["revision"].as_str().expect("registry revision");
    let profile = request(json!({
        "id":MODEL_ACCOUNT_ID,
        "tool":"codex",
        "label":"Review fixture",
        "credential":{"lane":"subscription_profile"},
        "enabled":true,
        "concurrencyCap":1,
        "createdAtUnixSeconds":1,
        "updatedAtUnixSeconds":1,
    }));
    let (code, added) = json_command(
        &fixture.path,
        &data,
        &["agent", "model", "add", "--profile", &profile, "--revision", revision],
    );
    assert_eq!(code, 0, "{added}");
    let settings_store = store::open_peer_sql_store(&data).expect("settings store");
    let mut settings = shared_types::AppSettings::default();
    settings.agents.codex_model = Some(
        shared_types::agent_tooling::ModelField::new(REVIEW_MODEL_ID.to_owned())
            .expect("review model"),
    );
    store::put_app_settings(&settings_store, &settings).expect("persist review model");
    store::put_local_task_launch_override(
        &settings_store,
        &store::LocalTaskLaunchOverride {
            program: PathBuf::from(CHECK_PROGRAM_PATH),
            arguments: Vec::new(),
            environment_allowlist: Vec::new(),
            guest_program: Some(GUEST_PROGRAM.to_owned()),
            guest_arguments: Vec::new(),
            guest_environment_names: Vec::new(),
        },
    )
    .expect("persist launch profile");
    drop(settings_store);
    let (code, enabled) = json_command(
        &fixture.path,
        &data,
        &["repo", "settings", "set", "repository.osSandboxAgentsEnabled", "true"],
    );
    assert_eq!(code, 0, "{enabled}");
    assert_eq!(enabled["result"]["repository"]["osSandboxAgentsEnabled"], true);
    let resource = resource.to_str().expect("resource path");
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["review", "local", "agent", "capability", "--resource-dir", resource])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data)
        .output()
        .expect("capability command");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let capability: Value = serde_json::from_slice(&output.stdout).expect("capability JSON");
    let sandbox_available = agents::os_sandbox::available();
    assert_eq!(capability["result"]["data"], sandbox_available);
    let start = request(json!({
        "repositoryPath":fixture.path.to_str().expect("repository path"),
        "localPullRequestId":"missing-review",
        "expectedRevisionOid":fixture.head.to_string(),
    }));
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args([
            "review",
            "local",
            "agent",
            "start",
            "--request",
            &start,
            "--resource-dir",
            resource,
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data)
        .output()
        .expect("start command");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let started: Value = serde_json::from_slice(&output.stdout).expect("start JSON");
    assert_eq!(started["result"]["data"]["kind"], "unavailable");
    assert_eq!(
        started["result"]["data"]["data"],
        if sandbox_available { "pullRequestUnavailable" } else { "runtimeUnavailable" }
    );

    let changed = detached_commit(&fixture, fixture.head, SECOND_CONTENT);
    let base = fixture.repo.find_object(fixture.head, None).expect("base object");
    fixture.repo.reset(&base, git2::ResetType::Hard, None).expect("clean repository");
    let (code, created) = json_command(
        &fixture.path,
        &data,
        &[
            "review",
            "create",
            REVIEW_ID,
            "--title",
            "Owned host review",
            "--base",
            &fixture.head.to_string(),
            "--head",
            &changed.to_string(),
        ],
    );
    assert_eq!(code, 0, "{created}");
    let start = request(json!({
        "repositoryPath":fixture.path.to_str().expect("repository path"),
        "localPullRequestId":REVIEW_ID,
        "expectedRevisionOid":created["result"]["data"]["revisionOid"],
    }));
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args([
            "review",
            "local",
            "agent",
            "start",
            "--request",
            &start,
            "--resource-dir",
            resource,
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data)
        .output()
        .expect("review command");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let refused: Value = serde_json::from_slice(&output.stdout).expect("review refusal JSON");
    assert_eq!(refused["result"]["data"]["kind"], "unavailable", "{refused}");
    assert_eq!(refused["result"]["data"]["data"], "runtimeUnavailable", "{refused}");
    let database = store::sql_database_path(&data);
    let mut connection =
        diesel::SqliteConnection::establish(database.to_str().expect("database path"))
            .expect("shared store");
    let runs: RunCount = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs")
        .get_result(&mut connection)
        .expect("review runs");
    assert_eq!(
        runs.count,
        if sandbox_available {
            EXPECTED_AVAILABLE_SANDBOX_REVIEW_RUNS
        } else {
            EXPECTED_UNAVAILABLE_SANDBOX_REVIEW_RUNS
        }
    );
}

#[test]
fn scheduled_corpus_reads_persisted_gui_snapshot() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("scheduled-data");
    let store = store::open_peer_sql_store(&data).expect("shared store");
    let snapshot = json!({"generation":7,"outcome":null,"error":{"code":"not_found","message":"scheduled sync failed","refusal":null}});
    store::put_scheduled_advisory_corpus_snapshot(&store, &snapshot).expect("persist snapshot");
    drop(store);
    let (code, scheduled) =
        json_command(&fixture.path, &data, &["dependency", "corpus", "scheduled"]);
    assert_eq!(code, 0, "{scheduled}");
    assert_eq!(scheduled["result"]["data"]["kind"], "available");
    assert_eq!(scheduled["result"]["data"]["data"]["snapshot"], snapshot);
}

#[test]
fn dependency_scheduled_report_marks_human_truncation_and_keeps_json_complete() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("data");
    let sql = store::open_app_sql_store(&data).expect("shared store");
    let message = "界".repeat(OVERSIZED_REPORT_CONTENT_BYTES);
    let snapshot = json!({
        "generation": 1,
        "outcome": null,
        "error": {"code":"transport","message":message.clone(),"refusal":null}
    });
    store::put_scheduled_advisory_corpus_snapshot(&sql, &snapshot).expect("persist snapshot");
    let human = command(&fixture.path, &data, &["dependency", "corpus", "scheduled"], false);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8(human.stdout).expect("human report");
    assert!(text.len() <= DEPENDENCY_HUMAN_REPORT_LIMIT_BYTES);
    assert!(text.contains(HUMAN_REPORT_TRUNCATION_NOTICE));
    let (code, complete) =
        json_command(&fixture.path, &data, &["dependency", "corpus", "scheduled"]);
    assert_eq!(code, 0, "{complete}");
    assert_eq!(complete["result"]["data"]["data"]["snapshot"]["error"]["message"], message);
}

#[test]
fn local_review_diff_marks_human_truncation_and_keeps_json_complete() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("data");
    let content = format!("{}\n", "changed content\n".repeat(OVERSIZED_REVIEW_LINE_COUNT));
    let head = detached_commit(&fixture, fixture.head, &content);
    let base = fixture.repo.find_object(fixture.head, None).expect("base object");
    fixture.repo.reset(&base, git2::ResetType::Hard, None).expect("clean target");
    let base_text = fixture.head.to_string();
    let head_text = head.to_string();
    let (code, created) = json_command(
        &fixture.path,
        &data,
        &[
            "review", "create", REVIEW_ID, "--title", "Quality", "--base", &base_text, "--head",
            &head_text,
        ],
    );
    assert_eq!(code, 0, "{created}");
    let revision = created["result"]["data"]["revisionOid"].as_str().expect("revision");
    let diff = request(json!({
        "repository_path": fixture.path.to_str().expect("UTF-8 repository"),
        "id": REVIEW_ID,
        "expected_revision_oid": revision,
    }));
    let args = ["review", "local", "diff", "--request", &diff];
    let human = command(&fixture.path, &data, &args, false);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8(human.stdout).expect("human report");
    assert!(text.len() <= REVIEW_HUMAN_REPORT_LIMIT_BYTES);
    assert!(text.contains(HUMAN_REPORT_TRUNCATION_NOTICE));
    let (code, complete) = json_command(&fixture.path, &data, &args);
    assert_eq!(code, 0, "{complete}");
    assert!(complete["result"]["data"].to_string().len() > REVIEW_HUMAN_REPORT_LIMIT_BYTES);
}

#[cfg(unix)]
#[tokio::test]
async fn local_review_quality_advances_diffs_resolves_checks_and_merges() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("data");
    let first = detached_commit(&fixture, fixture.head, SECOND_CONTENT);
    let second = detached_commit(&fixture, first, THIRD_CONTENT);
    let base = fixture.repo.find_object(fixture.head, None).expect("base object");
    fixture.repo.reset(&base, git2::ResetType::Hard, None).expect("clean target");
    let path = fixture.path.to_str().expect("UTF-8 repository");
    let first_text = first.to_string();
    let second_text = second.to_string();
    let base_text = fixture.head.to_string();
    let (code, created) = json_command(
        &fixture.path,
        &data,
        &[
            "review",
            "create",
            REVIEW_ID,
            "--title",
            "Quality",
            "--base",
            &base_text,
            "--head",
            &first_text,
        ],
    );
    assert_eq!(code, 0, "{created}");
    let revision = created["result"]["data"]["revisionOid"].as_str().expect("revision");

    let advance = request(json!({
        "repository_path": path,
        "id": REVIEW_ID,
        "expected_revision_oid": revision,
        "head": {"kind":"Commit", "data":{"oid":second_text}},
    }));
    let (code, advanced) =
        json_command(&fixture.path, &data, &["review", "local", "advance", "--request", &advance]);
    assert_eq!(code, 0, "{advanced}");
    common::assert_success(&advanced, "review.local.advance", "advance");
    assert_eq!(advanced["result"]["data"]["kind"], "Advanced");
    let revision = advanced["result"]["data"]["data"]["record"]["revision_oid"]
        .as_str()
        .expect("advanced revision");

    let diff =
        request(json!({"repository_path":path,"id":REVIEW_ID,"expected_revision_oid":revision}));
    let (code, diffed) =
        json_command(&fixture.path, &data, &["review", "local", "diff", "--request", &diff]);
    assert_eq!(code, 0, "{diffed}");
    common::assert_success(&diffed, "review.local.diff", "diff");
    assert_eq!(diffed["result"]["data"]["kind"], "Found");
    assert_eq!(
        diffed["result"]["data"]["data"]["diff"]["files"].as_array().expect("diff files").len(),
        1
    );
    let alias = fixture.path.join(".");
    let alias_diff = request(json!({
        "repository_path":alias.to_str().expect("alias path"),
        "id":REVIEW_ID,
        "expected_revision_oid":revision,
    }));
    let (code, alias_result) =
        json_command(&fixture.path, &data, &["review", "local", "diff", "--request", &alias_diff]);
    assert_eq!(code, 0, "{alias_result}");
    assert_eq!(alias_result["result"]["data"]["kind"], "Found");

    let (code, commented) = json_command(
        &fixture.path,
        &data,
        &[
            "review",
            "comment",
            REVIEW_ID,
            "--revision",
            revision,
            "--thread",
            THREAD_ID,
            "--comment-id",
            COMMENT_ID,
            "--file",
            common::TRACKED,
            "--line",
            "1",
            "--body",
            "Please check",
        ],
    );
    assert_eq!(code, 0, "{commented}");
    let revision = commented["result"]["data"]["revisionOid"].as_str().expect("thread revision");
    let resolve = request(
        json!({"repositoryPath":path,"localPullRequestId":REVIEW_ID,"expectedRevisionOid":revision,"threadId":THREAD_ID,"resolved":true}),
    );
    let (code, resolved) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "thread-resolve", "--request", &resolve],
    );
    assert_eq!(code, 0, "{resolved}");
    common::assert_success(&resolved, "review.local.thread-resolve", "threadResolve");
    assert_eq!(resolved["result"]["data"]["kind"], "updated");

    let checks =
        request(json!({"repository_path":path,"id":REVIEW_ID,"expected_head_oid":second_text}));
    let (code, run) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "check", "run", "--request", &checks],
    );
    assert_eq!(code, 0, "{run}");
    common::assert_success(&run, "review.local.check.run", "checkRun");
    assert_eq!(run["result"]["data"]["kind"], "Refused");
    assert_eq!(run["result"]["data"]["data"]["reason"]["kind"], "VmUnavailable");
    let missing_resources = command(
        &fixture.path,
        &data,
        &[
            "review",
            "local",
            "check",
            "run",
            "--request",
            &checks,
            "--resource-dir",
            fixture.path.to_str().expect("resource path"),
        ],
        true,
    );
    assert!(missing_resources.status.success());
    let unavailable: Value = serde_json::from_slice(&missing_resources.stdout).expect("VM refusal");
    assert_eq!(unavailable["result"]["data"]["data"]["reason"]["kind"], "VmUnavailable");

    let resources = review_resources(fixture.temp.path());
    let environment_only = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["review", "local", "check", "run", "--request", &checks])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data)
        .env(RESOURCE_DIR_ENV, &resources)
        .output()
        .expect("environment-only VM command");
    assert!(environment_only.status.success());
    let environment_only: Value =
        serde_json::from_slice(&environment_only.stdout).expect("environment-only check run JSON");
    assert_eq!(environment_only["result"]["data"]["kind"], "Refused");
    assert_eq!(environment_only["result"]["data"]["data"]["reason"]["kind"], "VmUnavailable");
    let explicit = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args([
            "review",
            "local",
            "check",
            "run",
            "--request",
            &checks,
            "--resource-dir",
            resources.to_str().expect("resource path"),
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data)
        .output()
        .expect("explicit VM command");
    assert!(explicit.status.success(), "{}", String::from_utf8_lossy(&explicit.stderr));
    let explicit: Value = serde_json::from_slice(&explicit.stdout).expect("check run JSON");
    assert_eq!(explicit["result"]["data"]["kind"], "Refused");
    assert_eq!(explicit["result"]["data"]["data"]["reason"]["kind"], "VmUnavailable");

    let latest = request(json!({"repository_path":path,"id":REVIEW_ID,"head_oid":second_text}));
    let (code, unconfigured) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "check", "latest", "--request", &latest],
    );
    assert_eq!(code, 0, "{unconfigured}");
    assert_eq!(unconfigured["result"]["data"]["kind"], "available");
    assert!(unconfigured["result"]["data"]["data"].is_null());

    let sql = Arc::new(store::open_peer_sql_store(&data).expect("shared SQL store"));
    let common = fixture.repo.path().canonicalize().expect("common repository");
    sql.put_local_check_definition(
        shared_types::LocalRepositoryIdentity::new(common.to_str().expect("common UTF-8")),
        shared_types::LocalCheckDefinition {
            name: CHECK_NAME.to_owned(),
            program: CHECK_PROGRAM.to_owned(),
            args: vec!["-c".to_owned(), CHECK_SCRIPT.to_owned()],
            timeout_secs: CHECK_TIMEOUT_SECONDS,
        },
    )
    .await
    .expect("check definition");
    let checked = workspace_runtime::local_review_quality::run_checks(
        &fixture.path,
        &common,
        sql.as_ref(),
        shared_types::RunLocalChecksRequest {
            repository_path: path.to_owned(),
            id: shared_types::LocalPullRequestId::new(REVIEW_ID),
            expected_head_oid: shared_types::LocalCommitOid::new(second_text.clone()),
        },
        Some(&AdmittedCheckGuest),
    )
    .await
    .expect("admitted check run");
    let shared_types::RunLocalChecksOutcome::Started { run: checked } = checked else {
        panic!("admitted check run refused")
    };
    assert_eq!(checked.checks.len(), EXPECTED_CHECK_RESULTS);
    assert_eq!(checked.checks[0].name, CHECK_NAME);
    assert_eq!(checked.checks[0].status, shared_types::LocalCheckStatus::Passed);
    assert_eq!(checked.verdict, shared_types::LocalCheckVerdict::Green);
    let (code, latest_check) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "check", "latest", "--request", &latest],
    );
    assert_eq!(code, 0, "{latest_check}");
    assert_eq!(latest_check["result"]["data"]["kind"], "available");
    assert_eq!(latest_check["result"]["data"]["data"]["verdict"]["kind"], "Green");

    let capability =
        json_command(&fixture.path, &data, &["review", "local", "agent", "capability"]);
    assert_eq!(capability.0, 0, "{}", capability.1);
    common::assert_success(&capability.1, "review.local.agent.capability", "agentCapability");
    let start = request(
        json!({"repositoryPath":path,"localPullRequestId":REVIEW_ID,"expectedRevisionOid":resolved["result"]["data"]["result"]["revisionOid"]}),
    );
    let (code, started) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "agent", "start", "--request", &start],
    );
    assert_eq!(code, 0, "{started}");
    assert_eq!(started["result"]["data"]["kind"], "unavailable");
    let reviewer = AdmittedReviewer { launches: AtomicUsize::new(0) };
    let review = gitvane_cli::commands::review_local::start_admitted_local_agent_review(
        &local_target(&fixture),
        &reviewer,
        Arc::clone(&sql),
        shared_types::local_agent_review::StartLocalAgentReviewRequest {
            repository_path: path.to_owned(),
            local_pull_request_id: shared_types::LocalPullRequestId::new(REVIEW_ID),
            expected_revision_oid: shared_types::LocalPullRequestRevisionOid::new(
                resolved["result"]["data"]["result"]["revisionOid"]
                    .as_str()
                    .expect("resolved revision"),
            ),
        },
    )
    .await
    .expect("fake review");
    assert_eq!(reviewer.launches.load(Ordering::Acquire), EXPECTED_REVIEW_LAUNCHES);
    let shared_types::local_agent_review::LocalAgentReviewOutcome::Available(report) = review
    else {
        panic!("fake reviewer must return a report")
    };
    assert_eq!(report.suggestions.len(), 1);
    let list = request(json!({"repositoryPath":path,"localPullRequestId":REVIEW_ID}));
    let (code, listed) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "agent", "list", "--request", &list],
    );
    assert_eq!(code, 0, "{listed}");
    common::assert_success(&listed, "review.local.agent.list", "agentList");
    assert_eq!(listed["result"]["data"]["data"]["reports"].as_array().expect("reports").len(), 1);
    let settle = request(
        json!({"repositoryPath":path,"localPullRequestId":REVIEW_ID,"expectedRevisionOid":report.source_revision_oid.as_str(),"suggestionId":report.suggestions[0].id,"accept":false}),
    );
    let (code, settled) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "agent", "settle", "--request", &settle],
    );
    assert_eq!(code, 0, "{settled}");
    common::assert_success(&settled, "review.local.agent.settle", "agentSettle");
    assert_eq!(settled["result"]["data"]["kind"], "rejected");

    let merge = request(json!({
        "repository_path":path,"id":REVIEW_ID,"strategy":"merge",
        "expected_head_oid":second_text,"expected_base_oid":base_text,
        "target_branch":fixture.repo.head().expect("HEAD").name().expect("branch ref"),
        "squash_message":null,
    }));
    let (code, merged) =
        json_command(&fixture.path, &data, &["review", "local", "merge", "--request", &merge]);
    assert_eq!(code, 0, "{merged}");
    common::assert_success(&merged, "review.local.merge", "merge");
    assert_eq!(merged["result"]["data"]["kind"], "Merged");
    let human = command(
        &fixture.path,
        &data,
        &["review", "local", "check", "latest", "--request", &latest],
        false,
    );
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(String::from_utf8_lossy(&human.stdout).contains(CHECK_NAME));
}

#[tokio::test]
async fn concurrent_cli_settlements_hold_one_app_data_lock_through_git_and_store_updates() {
    let fixture = common::repository();
    let data_directory = tempfile::tempdir().expect("data directory");
    let data = data_directory.path().join("app-data");
    let sql = store::open_app_sql_store(&data).expect("store");
    let head = detached_commit(&fixture, fixture.head, SECOND_CONTENT);
    let path = fixture.path.canonicalize().expect("repository path");
    let repository_path = path.to_str().expect("repository UTF-8");
    let created = git_engine::create_local_pull_request(
        repository_path,
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
            title: "review".to_owned(),
            base: fixture.head.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create local review");
    let git_engine::CreateLocalPullRequestOutcome::Created(record) = created else {
        panic!("local review refused")
    };
    let review = workspace_runtime::local_agent_review::start_local_agent_review(
        &FakeReviewer,
        &sql,
        shared_types::local_agent_review::StartLocalAgentReviewRequest {
            repository_path: repository_path.to_owned(),
            local_pull_request_id: shared_types::LocalPullRequestId::new(REVIEW_ID),
            expected_revision_oid: shared_types::LocalPullRequestRevisionOid::new(
                record.revision_oid.clone(),
            ),
        },
    )
    .await
    .expect("review");
    let shared_types::local_agent_review::LocalAgentReviewOutcome::Available(report) = review
    else {
        panic!("review unavailable")
    };
    assert_eq!(report.suggestions.len(), 1);
    let suggestion_id = &report.suggestions[0].id;
    let revision_oid = record.revision_oid.clone();
    let lock_path =
        data.join(workspace_runtime::local_agent_review::SUGGESTION_SETTLEMENT_LOCK_FILE);
    let lock = open(
        &lock_path,
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .expect("settlement lock file");
    flock(&lock, FlockOperation::LockExclusive).expect("hold settlement lock");
    let settle_request = |accept| {
        request(json!({
            "repositoryPath": repository_path,
            "localPullRequestId": REVIEW_ID,
            "expectedRevisionOid": revision_oid.clone(),
            "suggestionId": suggestion_id,
            "accept": accept,
        }))
    };
    let mut accept = settle_child(&path, &data, &settle_request(true));
    let mut reject = settle_child(&path, &data, &settle_request(false));
    std::thread::sleep(SETTLEMENT_LOCK_WAIT);
    assert!(accept.try_wait().expect("accept status").is_none());
    assert!(reject.try_wait().expect("reject status").is_none());
    let pending = store::get_local_agent_suggestion(
        &sql,
        repository_path.to_owned(),
        REVIEW_ID.to_owned(),
        suggestion_id.clone(),
        i64::MIN,
    )
    .await
    .expect("pending suggestion")
    .expect("suggestion exists");
    assert!(matches!(
        pending.state,
        shared_types::local_agent_review::LocalAgentSuggestionState::Pending
    ));
    drop(lock);
    let responses = [accept, reject].map(|child| {
        let output = child.wait_with_output().expect("settlement output");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice::<Value>(&output.stdout).expect("settlement response")
    });
    let kinds: Vec<_> = responses
        .iter()
        .map(|response| {
            common::assert_success(response, "review.local.agent.settle", "agentSettle");
            response["result"]["data"]["kind"].as_str().expect("settlement kind")
        })
        .collect();
    assert_eq!(kinds.iter().filter(|kind| **kind == "unavailable").count(), 1);
    let accepted = kinds.contains(&"accepted");
    assert!(accepted || kinds.contains(&"rejected"), "{responses:?}");
    let saved = store::get_local_agent_suggestion(
        &sql,
        repository_path.to_owned(),
        REVIEW_ID.to_owned(),
        suggestion_id.clone(),
        i64::MIN,
    )
    .await
    .expect("settled suggestion")
    .expect("suggestion exists");
    let reopened = git_engine::open_local_pull_request(
        repository_path,
        &git_engine::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
    )
    .expect("reopen local review");
    let git_engine::OpenLocalPullRequestOutcome::Found(reopened) = reopened else {
        panic!("local review missing")
    };
    let threads = git_engine::list_local_review_threads(
        repository_path,
        &git_engine::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
        &reopened.revision_oid,
    )
    .expect("list threads");
    let git_engine::ListLocalReviewThreadsOutcome::Listed { threads, .. } = threads else {
        panic!("thread listing unavailable")
    };
    if accepted {
        assert!(matches!(
            saved.state,
            shared_types::local_agent_review::LocalAgentSuggestionState::Accepted
        ));
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].id.as_str(), suggestion_id.as_str());
    } else {
        assert!(matches!(
            saved.state,
            shared_types::local_agent_review::LocalAgentSuggestionState::Rejected
        ));
        assert!(threads.is_empty());
    }
}

#[test]
fn dependency_analyze_compare_and_online_refusal_have_typed_json_and_human_reports() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("data");
    std::fs::write(
        fixture.path.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nunicode-width='0.2'\n",
    )
    .expect("base manifest");
    std::fs::write(fixture.path.join("Cargo.lock"), BASE_LOCKFILE).expect("base lockfile");
    let mut index = fixture.repo.index().expect("index");
    index.add_path(Path::new("Cargo.toml")).expect("base staged");
    index.add_path(Path::new("Cargo.lock")).expect("base lockfile staged");
    index.write().expect("index written");
    let tree =
        fixture.repo.find_tree(index.write_tree().expect("base tree")).expect("base tree found");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let parent = fixture.repo.find_commit(fixture.head).expect("parent");
    let base = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "base manifest", &tree, &[&parent])
        .expect("base committed");
    std::fs::write(
        fixture.path.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nunicode-width='0.3'\n",
    )
    .expect("head manifest");
    std::fs::write(fixture.path.join("Cargo.lock"), HEAD_LOCKFILE).expect("head lockfile");
    index.add_path(Path::new("Cargo.toml")).expect("head staged");
    index.add_path(Path::new("Cargo.lock")).expect("head lockfile staged");
    index.write().expect("head index written");
    let head_tree =
        fixture.repo.find_tree(index.write_tree().expect("head tree")).expect("head tree found");
    let base_commit = fixture.repo.find_commit(base).expect("base commit");
    let head = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "head manifest", &head_tree, &[&base_commit])
        .expect("head committed");
    install_fixture_corpus(&data);
    let scope = request(
        json!({"selectionId":"quality","generation":1,"headRevision":head.to_string(),"baseRevision":base.to_string(),"ecosystems":["cratesIo"]}),
    );
    let (code, analyzed) =
        json_command(&fixture.path, &data, &["dependency", "analyze", "--scope", &scope]);
    assert_eq!(code, 0, "{analyzed}");
    common::assert_success(&analyzed, "dependency.analyze", "analyze");
    assert_eq!(analyzed["result"]["data"]["insights"].as_array().expect("insights").len(), 1);
    assert_eq!(
        analyzed["result"]["data"]["provenance"][0]["provenance"]["bundleRevisionSha256"],
        FIXTURE_DIGEST_BYTE.repeat(shared_types::ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)
    );
    let resolved_version = &analyzed["result"]["data"]["insights"][0]["resolved"]["version"];
    assert_eq!(resolved_version.as_str(), Some(FIXTURE_FIXED_VERSION));
    let selector = request(json!({
        "identity": analyzed["result"]["data"]["insights"][0]["identity"],
        "version": resolved_version,
    }));
    let (code, insight) = json_command(
        &fixture.path,
        &data,
        &["dependency", "insight", "--scope", &scope, "--selector", &selector],
    );
    assert_eq!(code, 0, "{insight}");
    common::assert_success(&insight, "dependency.insight", "insight");
    assert_eq!(insight["result"]["data"]["identity"]["name"], "unicode-width");
    let (code, compared) =
        json_command(&fixture.path, &data, &["dependency", "compare", "--scope", &scope]);
    assert_eq!(code, 0, "{compared}");
    common::assert_success(&compared, "dependency.compare", "compare");
    assert_eq!(compared["result"]["data"]["fixed"].as_array().expect("fixed advisories").len(), 1);
    let (code, refused) = json_command(
        &fixture.path,
        &data,
        &["dependency", "corpus", "scan", "--scope", &scope, "--visible", "[]"],
    );
    assert_ne!(code, 0, "{refused}");
    assert_eq!(refused["status"], "failure");
    assert_eq!(refused["class"], "refused");
    assert_eq!(refused["code"], "dependency_insights");
    assert_eq!(
        refused["message"],
        "dependency insights rejected: online dependency scanning is disabled"
    );
    let (code, status) = json_command(&fixture.path, &data, &["dependency", "corpus", "status"]);
    assert_eq!(code, 0, "{status}");
    common::assert_success(&status, "dependency.corpus.status", "status");
    let (code, scheduled) =
        json_command(&fixture.path, &data, &["dependency", "corpus", "scheduled"]);
    assert_eq!(code, 0, "{scheduled}");
    assert_eq!(scheduled["result"]["data"]["kind"], "unavailable");
    let sync = request(
        json!({"ecosystems":["cratesIo"],"budget_bytes":shared_types::DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,"force":false}),
    );
    let (code, denied) =
        json_command(&fixture.path, &data, &["dependency", "corpus", "sync", "--request", &sync]);
    assert_ne!(code, 0, "{denied}");
    assert!(denied.to_string().contains("network"), "{denied}");
    let human = command(&fixture.path, &data, &["dependency", "analyze", "--scope", &scope], false);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(String::from_utf8_lossy(&human.stdout).contains("unicode-width"));
}
