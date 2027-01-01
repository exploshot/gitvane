use crate::common;

use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::future::Future;
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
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
const RESOURCE_DIR_ENV: &str = "GITVANE_RESOURCE_DIR";
const CHECK_TIMEOUT_SECONDS: u64 = 5;
const CHECK_SESSION_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHECK_EXIT_SEQUENCE: u64 = 1;
const CHECK_EXIT_CODE: i32 = 0;
const SETTLEMENT_LOCK_WAIT: Duration = Duration::from_secs(6);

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
    fn admit_commit(&self, _repo_path: &str, _head_oid: &str) -> Result<(), shared_errors::Error> {
        Ok(())
    }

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
    let created = engine_git::create_local_pull_request(
        path,
        &engine_git::CreateLocalPullRequestRequest {
            id: engine_git::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
            title: "admitted review".to_owned(),
            base: fixture.head.to_string(),
            head: head.to_string(),
        },
        engine_git::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create local review");
    let engine_git::CreateLocalPullRequestOutcome::Created(record) = created else {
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
async fn local_review_agent_settle_refuses_git_swap_during_settlement_before_mutation() {
    let fixture = common::repository();
    let start = admitted_review_request(&fixture);
    let local = local_target(&fixture);
    let store = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("data")).expect("review store"),
    );
    let reviewed =
        review_fixture(&FakeReviewer, store.as_ref(), start.clone()).await.expect("saved review");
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
    assert_eq!(refusal.code(), "repository_not_in_session");
    let id = engine_git::LocalPullRequestId::parse(REVIEW_ID).expect("review ID");
    let reopened =
        engine_git::open_local_pull_request(fixture.path.to_str().expect("repository path"), &id)
            .expect("replacement review");
    let engine_git::OpenLocalPullRequestOutcome::Found(reopened) = reopened else {
        panic!("replacement review missing")
    };
    assert_eq!(reopened.revision_oid, report.source_revision_oid.as_str());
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

fn command(repo: &Path, data: &Path, args: &[&str], json_output: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repo).env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data);
    if json_output {
        command.arg("--json");
    }
    command.args(args).output().expect("gv invocation")
}

fn json_command(repo: &Path, data: &Path, args: &[&str]) -> (i32, Value) {
    common::json_data(data, repo, args)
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
    test_support::write_and_stage(&fixture.repo, common::TRACKED, content);
    test_support::commit_staged_to(
        &fixture.repo,
        None,
        &[parent],
        "quality change",
        &common::signature(),
    )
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
                    notice: None,
                },
            })],
            &[],
        )
        .expect("install fixture advisory");
    corpus.update_pointer(now).expect("publish fixture corpus");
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
    let (code, chosen) =
        json_command(&fixture.path, &data, &["repo", "settings", "set", "agents.runs", "microvm"]);
    assert_eq!(code, 0, "{chosen}");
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
    let created = engine_git::create_local_pull_request(
        repository_path,
        &engine_git::CreateLocalPullRequestRequest {
            id: engine_git::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
            title: "review".to_owned(),
            base: fixture.head.to_string(),
            head: head.to_string(),
        },
        engine_git::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create local review");
    let engine_git::CreateLocalPullRequestOutcome::Created(record) = created else {
        panic!("local review refused")
    };
    let review = review_fixture(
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
        assert!(
            output.status.success(),
            "{}\nstdout: {}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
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
    let threads = workspace_runtime::local_review_threads::ReviewThreads::open(
        &sql,
        repository_path,
        &engine_git::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
    )
    .expect("open threads")
    .threads()
    .expect("list threads");
    if accepted {
        assert!(matches!(
            saved.state,
            shared_types::local_agent_review::LocalAgentSuggestionState::Accepted
        ));
        assert_eq!(threads.len(), 1);
        assert_eq!(&threads[0].id, suggestion_id);
    } else {
        assert!(matches!(
            saved.state,
            shared_types::local_agent_review::LocalAgentSuggestionState::Rejected
        ));
        assert!(threads.is_empty());
    }
}

fn dependency_fixture() -> (common::Fixture, std::path::PathBuf, String, String) {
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
    let signature = crate::common::signature();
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
    let settings_store = store::open_peer_sql_store(&data).expect("settings store");
    let mut offline = shared_types::AppSettings::default();
    offline.dependency_insights.network_mode = shared_types::DependencyNetworkMode::Offline;
    store::put_app_settings(&settings_store, &offline).expect("store offline mode");
    drop((settings_store, tree, parent, head_tree, base_commit));
    (fixture, data, base.to_string(), head.to_string())
}

#[test]
fn dependency_diff_reads_the_licences_the_running_app_holds() {
    let (fixture, data, base, head) = dependency_fixture();
    let settings_store = store::open_peer_sql_store(&data).expect("settings store");
    let mut online = shared_types::AppSettings::default();
    online.dependency_insights.network_mode = shared_types::DependencyNetworkMode::Online;
    store::put_app_settings(&settings_store, &online).expect("store online mode");
    drop(settings_store);
    let app_cache = store::open_cache_engine(&data).expect("app cache");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs();
    for (declared, version, license) in [("0.2", "0.2.0", "MIT"), ("0.3", "0.3.0", "GPL-3.0-only")]
    {
        let releases = shared_types::ReleaseAvailability {
            license: Some(license.to_owned()),
            ..shared_types::ReleaseAvailability::default()
        };
        let ecosystem = shared_types::Ecosystem::CratesIo.name();
        let key = [ecosystem, "unicode-width", declared, version];
        store::put_registry_release_cache(&app_cache, &key, now, &releases).expect("held release");
    }
    let (code, compared) = json_command(
        &fixture.path,
        &data,
        &["dependency", "diff", "--base", &base, "--head", &head],
    );
    assert_eq!(code, 0, "{compared}");
    let license = &compared["result"]["data"]["licenses"][0]["license"];
    assert_eq!(license["before"], "MIT", "{compared}");
    assert_eq!(license["after"], "GPL-3.0-only", "{compared}");
}

#[test]
fn dependency_tree_why_locate_usages_and_bump_answer_with_checked_facts() {
    let (fixture, data, base, _) = dependency_fixture();
    common::commit_file(&fixture, "src/lib.rs", "use unicode_width::UnicodeWidthStr;\n");
    let ask = |args: &[&str], operation: &str| {
        let (code, reply) =
            json_command(&fixture.path, &data, &[&["dependency"][..], args].concat());
        assert_eq!(code, 0, "{reply}");
        common::assert_success(&reply, &format!("dependency.{}", args[0]), operation);
        reply["result"]["data"].clone()
    };
    let tree = ask(&["tree", "Cargo.toml", "--rev", &base], "tree");
    assert_eq!(tree["nodes"].as_array().expect("tree nodes").len(), 1, "{tree}");
    assert_eq!(tree["nodes"][0]["status"], "vulnerable");
    assert_eq!(tree["nodes"][0]["advisoryCount"], 1);
    let why = ask(&["why", "unicode-width"], "why");
    assert_eq!(why.as_array().expect("versions").len(), 1, "{why}");
    assert_eq!(why[0]["paths"][0]["hops"][0]["name"], "unicode-width");
    assert_eq!(why[0]["locations"]["lockfile"]["path"], "Cargo.lock");
    let locations = ask(&["locate", "unicode-width"], "locate");
    assert_eq!(locations["manifest"]["path"], "Cargo.toml");
    assert_eq!(locations["lockfile"]["path"], "Cargo.lock");
    let usages = ask(&["usages", "unicode-width"], "usages");
    assert_eq!(usages["usages"].as_array().expect("usages").len(), 1, "{usages}");
    assert_eq!(usages["usages"][0]["path"], "src/lib.rs");
    let reports: [(&[&str], &str); 4] = [
        (&["tree", "Cargo.toml"], "Dependency tree"),
        (&["why", "unicode-width"], "Locked versions"),
        (&["locate", "unicode-width"], "Dependency locations"),
        (&["usages", "unicode-width"], "Dependency usages"),
    ];
    for (args, title) in reports {
        let args = [&["dependency"][..], args].concat();
        let human = command(&fixture.path, &data, &args, false);
        assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
        let shown = String::from_utf8_lossy(&human.stdout);
        assert_eq!(shown.lines().next(), Some(title), "{shown}");
        assert!(shown.lines().count() >= 3, "{shown}");
    }
    let bump = ["bump", "unicode-width", "--to", "0.4.0"];
    let preview = ask(&bump, "preview");
    assert_eq!(preview["to"], "0.4.0");
    let applied = ask(&[&bump[..], &["--apply"]].concat(), "apply");
    assert_eq!(applied, json!({"filesWritten": 1, "lockfileUnchanged": "resolutionChanges"}));
    let manifest = std::fs::read_to_string(fixture.path.join("Cargo.toml")).expect("manifest");
    assert!(manifest.contains("unicode-width='0.4.0'"), "{manifest}");
}

#[test]
fn dependency_list_diff_corpus_and_online_refusal_have_typed_json_and_human_reports() {
    let (fixture, data, base, head) = dependency_fixture();
    let (code, listed) =
        json_command(&fixture.path, &data, &["dependency", "list", "--rev", &head]);
    assert_eq!(code, 0, "{listed}");
    common::assert_success(&listed, "dependency.list", "list");
    let rows = &listed["result"]["data"]["dependencies"];
    assert_eq!(rows.as_array().expect("dependencies").len(), 1);
    assert_eq!(
        rows[0]["provenance"]["bundleRevisionSha256"],
        FIXTURE_DIGEST_BYTE.repeat(shared_types::ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)
    );
    assert_eq!(rows[0]["resolved"]["version"].as_str(), Some(FIXTURE_FIXED_VERSION));
    assert_eq!(rows[0]["identity"]["name"], "unicode-width");
    let (code, compared) = json_command(
        &fixture.path,
        &data,
        &["dependency", "diff", "--base", &base, "--head", &head],
    );
    assert_eq!(code, 0, "{compared}");
    common::assert_success(&compared, "dependency.diff", "diff");
    assert_eq!(compared["result"]["data"]["fixed"].as_array().expect("fixed advisories").len(), 1);
    let (code, refused) =
        json_command(&fixture.path, &data, &["dependency", "list", "--rev", &head, "--outdated"]);
    assert_ne!(code, 0, "{refused}");
    assert_eq!(refused["status"], "failure");
    assert_eq!(refused["class"], "refused");
    assert_eq!(refused["code"], "dependency_insights");
    assert_eq!(refused["message"], "online dependency scanning is disabled");
    let (code, status) = json_command(&fixture.path, &data, &["dependency", "corpus", "status"]);
    assert_eq!(code, 0, "{status}");
    common::assert_success(&status, "dependency.corpus.status", "status");
    let (code, scheduled) =
        json_command(&fixture.path, &data, &["dependency", "corpus", "scheduled"]);
    assert_eq!(code, 0, "{scheduled}");
    assert_eq!(scheduled["result"]["data"]["kind"], "unavailable");
    let human = command(&fixture.path, &data, &["dependency", "list", "--rev", &head], false);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let shown = String::from_utf8_lossy(&human.stdout);
    let rows: Vec<Vec<&str>> =
        shown.lines().map(|line| line.split_whitespace().collect()).collect();
    assert_eq!(rows[1], ["NAME", "VERSION", "ECOSYSTEM", "FILE"], "{shown}");
    assert_eq!(rows[2], ["unicode-width", FIXTURE_FIXED_VERSION, "cratesIo", "Cargo.toml"]);
    assert_eq!(rows[3], ["Total:", "1", "(cratesIo", "1)"], "{shown}");
}

async fn review_fixture(
    reviewer: &dyn LocalReviewer,
    store: &store::SqlStore,
    request: shared_types::local_agent_review::StartLocalAgentReviewRequest,
) -> shared_errors::Result<shared_types::local_agent_review::LocalAgentReviewOutcome> {
    let prepared = match workspace_runtime::local_agent_review::prepare_local_agent_review(request)?
    {
        Ok(prepared) => prepared,
        Err(reason) => {
            return Ok(shared_types::local_agent_review::LocalAgentReviewOutcome::Unavailable(
                reason,
            ));
        }
    };
    let reviewed = reviewer.review(prepared.run_request()).await;
    workspace_runtime::local_agent_review::complete_local_agent_review(store, prepared, reviewed)
        .await
}
