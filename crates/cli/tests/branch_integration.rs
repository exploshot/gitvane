use crate::common::{gv_in, json_in};
use git2::{Oid, Repository, Signature, WorktreeAddOptions, build::CheckoutBuilder};
use gitvane_cli::commands::integrate::session_listing_with;
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::BranchIntegrationSession;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const MAIN: &str = "refs/heads/main";
const FEATURE: &str = "refs/heads/feature";
const FILE: &str = "file.txt";
const OTHER: &str = "other.txt";
const BASE: &str = "base\n";
const SOURCE: &str = "source\n";
const TARGET: &str = "target\n";
const PREVIEW_TARGET_LIMIT: usize = 1024;
const UNAVAILABLE_WORKTREE: &str = "unavailable-integration";
const UNAVAILABLE_BRANCH: &str = "refs/heads/unavailable-integration";
const INTEGRATION_MARKER: &str = "gitvane-branch-integration.json";
const INTEGRATION_MARKER_VERSION: u32 = 1;
const EXPECTED_SESSION_COUNT: usize = 2;
const STRUCTURAL_FILE: &str = "sample.rs";
const STRUCTURAL_CORPUS: &str =
    "../git-engine/tests/fixtures/stack_restack_source/rs_adjacent_functions";
const STRUCTURAL_ROOT: &str = "refs/heads/structural-root";

struct Fixture {
    _directory: tempfile::TempDir,
    path: PathBuf,
    repository: Repository,
    base: Oid,
    source: Oid,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repository");
        let repository = Repository::init(&path).expect("repository");
        let mut config = repository.config().expect("config");
        config.set_str("user.name", "Integration fixture").expect("name");
        config.set_str("user.email", "integration@example.invalid").expect("email");
        drop(config);
        let base = commit(&repository, MAIN, &[], &[(FILE, BASE)], "base");
        let source = commit(&repository, FEATURE, &[base], &[(FILE, SOURCE)], "source");
        repository.set_head(MAIN).expect("main checkout");
        checkout(&repository);
        Self { _directory: directory, path, repository, base, source }
    }

    fn structural() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repository");
        let repository = Repository::init(&path).expect("repository");
        let mut config = repository.config().expect("config");
        config.set_str("user.name", "Integration fixture").expect("name");
        config.set_str("user.email", "integration@example.invalid").expect("email");
        drop(config);
        let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS);
        let content = |name: &str| {
            fs::read_to_string(corpus.join(format!("{name}.rs"))).expect("structural corpus")
        };
        let root = commit(
            &repository,
            STRUCTURAL_ROOT,
            &[],
            &[(STRUCTURAL_FILE, &content("base"))],
            "root",
        );
        let target =
            commit(&repository, MAIN, &[root], &[(STRUCTURAL_FILE, &content("ours"))], "target");
        let source = commit(
            &repository,
            FEATURE,
            &[root],
            &[(STRUCTURAL_FILE, &content("theirs"))],
            "source",
        );
        repository.set_head(MAIN).expect("main checkout");
        checkout(&repository);
        Self { _directory: directory, path, repository, base: target, source }
    }

    fn conflict(&self) -> Oid {
        let target = commit(&self.repository, MAIN, &[self.base], &[(FILE, TARGET)], "target");
        checkout(&self.repository);
        target
    }

    fn diverge_without_conflict(&self) -> Oid {
        let target = commit(
            &self.repository,
            MAIN,
            &[self.base],
            &[(FILE, BASE), (OTHER, TARGET)],
            "target",
        );
        checkout(&self.repository);
        target
    }

    fn run(&self, operation: &str, target: Oid) -> (i32, Value) {
        json_in(
            &self.path,
            [
                "branch",
                "integrate",
                "run",
                FEATURE,
                MAIN,
                operation,
                "--expected-source-oid",
                &self.source.to_string(),
                "--expected-target-oid",
                &target.to_string(),
                "--confirm",
            ],
        )
    }

    fn sessions(&self) -> Value {
        let (exit, reply) = json_in(&self.path, ["branch", "integrate", "sessions"]);
        assert_eq!(exit, 0, "{reply}");
        let sessions = reply["result"].as_array().expect("session array");
        assert_eq!(sessions.len(), 1);
        sessions[0].clone()
    }

    fn session_json(&self) -> String {
        serde_json::to_string(&self.sessions()).expect("session JSON")
    }
}

fn json_with_data(repository: &Path, data: &Path, arguments: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .args(arguments)
        .output()
        .expect("gv output");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("exit code"),
        serde_json::from_slice(&output.stdout).expect("JSON reply"),
    )
}

#[test]
fn branch_integration_uses_saved_structural_merge_setting() {
    let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS);
    let expected = fs::read(corpus.join("expected.rs")).expect("expected merge");
    for operation in ["merge", "rebase"] {
        for (enabled, value) in [(true, "true"), (false, "false")] {
            let fixture = Fixture::structural();
            let data = tempfile::tempdir().expect("app data");
            let (setting_exit, setting) = json_with_data(
                &fixture.path,
                data.path(),
                &["repo", "settings", "set", "repository.structuralMergeEnabled", value],
            );
            assert_eq!(setting_exit, 0, "{setting}");
            assert_eq!(setting["result"]["repository"]["structuralMergeEnabled"], enabled);
            let source = fixture.source.to_string();
            let target = fixture.base.to_string();
            let (exit, outcome) = json_with_data(
                &fixture.path,
                data.path(),
                &[
                    "branch",
                    "integrate",
                    "run",
                    FEATURE,
                    MAIN,
                    operation,
                    "--expected-source-oid",
                    &source,
                    "--expected-target-oid",
                    &target,
                    "--confirm",
                ],
            );
            if enabled {
                assert_eq!(exit, 0, "{outcome}");
                assert_eq!(outcome["result"]["kind"], "applied");
                let integrated = if operation == "merge" { MAIN } else { FEATURE };
                let oid = fixture.repository.refname_to_id(integrated).expect("integrated branch");
                let commit = fixture.repository.find_commit(oid).expect("merge commit");
                let tree = commit.tree().expect("merge tree");
                let entry = tree.get_name(STRUCTURAL_FILE).expect("merged path");
                let blob = fixture.repository.find_blob(entry.id()).expect("merged blob");
                assert_eq!(blob.content(), expected);
            } else {
                assert_eq!(exit, 5, "{outcome}");
                assert_eq!(outcome["result"]["kind"], "conflicted");
                assert_eq!(
                    fixture.repository.refname_to_id(MAIN).expect("target tip"),
                    fixture.base
                );
                assert_eq!(
                    fixture.repository.refname_to_id(FEATURE).expect("source tip"),
                    fixture.source
                );
            }
        }
    }
}

fn commit(
    repository: &Repository,
    reference: &str,
    parents: &[Oid],
    files: &[(&str, &str)],
    message: &str,
) -> Oid {
    let mut builder = repository.treebuilder(None).expect("tree builder");
    for (path, content) in files {
        let blob = repository.blob(content.as_bytes()).expect("blob");
        builder.insert(path, blob, 0o100644).expect("tree entry");
    }
    let tree = repository.find_tree(builder.write().expect("write tree")).expect("tree");
    let parents =
        parents.iter().map(|oid| repository.find_commit(*oid).expect("parent")).collect::<Vec<_>>();
    let signature =
        Signature::now("Integration fixture", "integration@example.invalid").expect("signature");
    repository
        .commit(
            Some(reference),
            &signature,
            &signature,
            message,
            &tree,
            &parents.iter().collect::<Vec<_>>(),
        )
        .expect("commit")
}

fn checkout(repository: &Repository) {
    let mut options = CheckoutBuilder::new();
    options.force();
    repository.checkout_head(Some(&mut options)).expect("checkout");
}

fn session_command(fixture: &Fixture, verb: &str, session: &str) -> (i32, Value) {
    json_in(&fixture.path, ["branch", "integrate", verb, "--session-json", session])
}

#[test]
fn branch_integration_preview_moved_fast_forward_and_undo_have_typed_receipts() {
    let fixture = Fixture::new();
    let (preview_exit, preview) =
        json_in(&fixture.path, ["branch", "integrate", "preview", FEATURE]);
    assert_eq!(preview_exit, 0, "{preview}");
    assert_eq!(preview["result"]["sourceOid"], fixture.source.to_string());
    let candidates = preview["result"]["candidates"].as_array().expect("candidates");
    assert!(!candidates.is_empty());
    let main = candidates.iter().find(|item| item["targetRef"] == MAIN).expect("main candidate");
    assert_eq!(main["targetOid"], fixture.base.to_string());
    assert_eq!(main["fastForward"], json!(true));
    let human = gv_in(&fixture.path, ["branch", "integrate", "preview", FEATURE]);
    assert_eq!(human.status.code(), Some(0));
    assert!(String::from_utf8(human.stdout).expect("human preview").contains(MAIN));

    let (moved_exit, moved) = json_in(
        &fixture.path,
        [
            "branch",
            "integrate",
            "moved",
            &fixture.source.to_string(),
            &fixture.base.to_string(),
            "--limit",
            "1",
        ],
    );
    assert_eq!(moved_exit, 0, "{moved}");
    assert_eq!(moved["result"].as_array().expect("moved commits").len(), 1);
    assert_eq!(moved["result"][0], fixture.source.to_string());

    let (exit, applied) = fixture.run("fast-forward", fixture.base);
    assert_eq!(exit, 0, "{applied}");
    assert_eq!(applied["result"]["kind"], "applied");
    assert_eq!(applied["result"]["resultOid"], fixture.source.to_string());
    assert_eq!(fixture.repository.refname_to_id(MAIN).expect("main tip"), fixture.source);
    let (missing_undo_exit, missing_undo) = json_in(
        &fixture.path,
        [
            "branch",
            "integrate",
            "undo",
            MAIN,
            &fixture.source.to_string(),
            &fixture.base.to_string(),
        ],
    );
    assert_eq!(missing_undo_exit, 2, "{missing_undo}");
    assert_eq!(fixture.repository.refname_to_id(MAIN).expect("unchanged main"), fixture.source);
    let (undo_exit, undone) = json_in(
        &fixture.path,
        [
            "branch",
            "integrate",
            "undo",
            MAIN,
            &fixture.source.to_string(),
            &fixture.base.to_string(),
            "--confirm",
        ],
    );
    assert_eq!(undo_exit, 0, "{undone}");
    assert_eq!(undone["result"]["kind"], "undone");
    assert_eq!(fixture.repository.refname_to_id(MAIN).expect("restored main"), fixture.base);
    let (stale_exit, stale) = json_in(
        &fixture.path,
        [
            "branch",
            "integrate",
            "undo",
            MAIN,
            &fixture.source.to_string(),
            &fixture.base.to_string(),
            "--confirm",
        ],
    );
    assert_eq!(stale_exit, 4, "{stale}");
    assert_eq!(stale["code"], "branch_integration");
    assert_eq!(stale["class"], "refused");
}

#[test]
fn branch_integration_run_requires_confirmation_and_refuses_stale_preview() {
    let fixture = Fixture::new();
    let (missing_exit, missing) = json_in(
        &fixture.path,
        [
            "branch",
            "integrate",
            "run",
            FEATURE,
            MAIN,
            "fast-forward",
            "--expected-source-oid",
            &fixture.source.to_string(),
            "--expected-target-oid",
            &fixture.base.to_string(),
        ],
    );
    assert_eq!(missing_exit, 2, "{missing}");
    assert_eq!(missing["class"], "invalid_input");
    let new_target = fixture.diverge_without_conflict();
    let (stale_exit, stale) = fixture.run("merge", fixture.base);
    assert_eq!(stale_exit, 4, "{stale}");
    assert_eq!(stale["code"], "branch_integration");
    assert_eq!(fixture.repository.refname_to_id(MAIN).expect("target tip"), new_target);
}

#[test]
fn branch_integration_targeted_preview_and_run_beyond_preview_target_limit() {
    let fixture = Fixture::new();
    for index in 0..=PREVIEW_TARGET_LIMIT {
        let reference = format!("refs/heads/extra-{index:04}");
        fixture.repository.reference(&reference, fixture.base, true, "fixture").expect("branch");
    }
    let (preview_exit, preview) =
        json_with_slow_jobs(&fixture.path, ["branch", "integrate", "preview", FEATURE]);
    assert_ne!(preview_exit, 0, "{preview}");
    let (targeted_exit, targeted) = json_with_slow_jobs(
        &fixture.path,
        ["branch", "integrate", "preview", FEATURE, "--target-ref", MAIN],
    );
    assert_eq!(targeted_exit, 0, "{targeted}");
    let candidates = targeted["result"]["candidates"].as_array().expect("targeted candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["targetRef"], MAIN);
    let (run_exit, run) = json_with_slow_jobs(
        &fixture.path,
        [
            "branch",
            "integrate",
            "run",
            FEATURE,
            MAIN,
            "fast-forward",
            "--expected-source-oid",
            &fixture.source.to_string(),
            "--expected-target-oid",
            &fixture.base.to_string(),
            "--confirm",
        ],
    );
    assert_eq!(run_exit, 0, "{run}");
    assert_eq!(fixture.repository.refname_to_id(MAIN).expect("main tip"), fixture.source);
}

fn json_with_slow_jobs<const N: usize>(repository: &Path, arguments: [&str; N]) -> (i32, Value) {
    let output = gv_in(repository, ["--json"].into_iter().chain(arguments));
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        let event: Value = serde_json::from_str(line).expect("slow job event JSON");
        assert_eq!(event["event"], "slowGitJob", "{event}");
        assert!(event["totalMs"].as_u64().is_some(), "{event}");
    }
    (
        output.status.code().expect("gv exit code"),
        serde_json::from_slice(&output.stdout).expect("gv JSON reply"),
    )
}

#[test]
fn branch_integration_undo_preview_rejects_invalid_previous_commit() {
    let fixture = Fixture::new();
    let (run_exit, run) = fixture.run("fast-forward", fixture.base);
    assert_eq!(run_exit, 0, "{run}");
    let missing = "0000000000000000000000000000000000000000";
    let (preview_exit, preview) = json_in(
        &fixture.path,
        ["branch", "integrate", "undo-preview", MAIN, &fixture.source.to_string(), missing],
    );
    assert_ne!(preview_exit, 0, "{preview}");
    assert_ne!(preview["code"], "success");
    let (unrelated_exit, unrelated) = json_in(
        &fixture.path,
        [
            "branch",
            "integrate",
            "undo-preview",
            MAIN,
            &fixture.source.to_string(),
            &fixture.source.to_string(),
        ],
    );
    assert_ne!(unrelated_exit, 0, "{unrelated}");
}

#[test]
fn branch_integration_merge_conflict_can_be_resolved_and_continued() {
    let fixture = Fixture::new();
    let target = fixture.conflict();
    let (exit, paused) = fixture.run("merge", target);
    assert_eq!(exit, 5, "{paused}");
    assert_eq!(paused["class"], "conflict");
    assert_eq!(paused["result"]["kind"], "conflicted");
    let session = fixture.session_json();
    let human_sessions = gv_in(&fixture.path, ["branch", "integrate", "sessions"]);
    assert_eq!(human_sessions.status.code(), Some(0));
    let human_sessions = String::from_utf8(human_sessions.stdout).expect("human session");
    assert!(human_sessions.contains(MAIN));
    assert!(human_sessions.contains("(conflicted)"));
    let (conflicts_exit, conflicts) = session_command(&fixture, "conflicts", &session);
    assert_eq!(conflicts_exit, 0, "{conflicts}");
    assert_eq!(conflicts["result"].as_array().expect("conflicts").len(), 1);
    assert_eq!(conflicts["result"][0]["path"], FILE);
    let human_conflicts =
        gv_in(&fixture.path, ["branch", "integrate", "conflicts", "--session-json", &session]);
    assert_eq!(human_conflicts.status.code(), Some(0));
    assert!(String::from_utf8(human_conflicts.stdout).expect("human conflicts").contains(FILE));
    let resolution = json!([{"path": FILE, "choice": {"kind": "theirs"}}]).to_string();
    let (resolved_exit, resolved) = json_in(
        &fixture.path,
        [
            "branch",
            "integrate",
            "resolve",
            "--session-json",
            &session,
            "--resolutions-json",
            &resolution,
        ],
    );
    assert_eq!(resolved_exit, 0, "{resolved}");
    assert_eq!(resolved["result"]["resolvedPaths"], json!([FILE]));
    let ready = gv_in(&fixture.path, ["branch", "integrate", "sessions"]);
    assert_eq!(ready.status.code(), Some(0));
    let ready = String::from_utf8(ready.stdout).expect("ready session");
    assert!(ready.contains("(ready to continue)"), "{ready}");
    assert!(!ready.contains("(conflicted)"), "{ready}");
    let (continue_exit, applied) = session_command(&fixture, "continue-merge", &session);
    assert_eq!(continue_exit, 0, "{applied}");
    assert_eq!(applied["result"]["kind"], "applied");
    assert_eq!(fixture.repository.state(), git2::RepositoryState::Clean);
    let (stale_exit, stale) = session_command(&fixture, "continue-merge", &session);
    assert_eq!(stale_exit, 4, "{stale}");
    assert_eq!(stale["code"], "branch_integration");
}

#[tokio::test]
async fn session_listing_marks_a_disappeared_session_unavailable_and_keeps_the_next() {
    let fixture = Fixture::new();
    let target = fixture.conflict();
    let (exit, paused) = fixture.run("merge", target);
    assert_eq!(exit, 5, "{paused}");
    let first = fixture.sessions();
    assert_eq!(first["conflictState"]["kind"], "conflicted");
    assert_eq!(first["conflictState"]["remainingConflicts"], 1);
    let missing: BranchIntegrationSession = serde_json::from_value(first).expect("listed session");
    let mut remaining = missing.clone();
    remaining.worktree_path.push_str("-remaining");
    let missing_path = missing.worktree_path.clone();
    let output = session_listing_with(vec![missing, remaining], |session| {
        let missing_path = missing_path.clone();
        async move {
            if session.worktree_path == missing_path {
                Err(Error::RepositoryPathUnavailable { path: PathBuf::from(missing_path) }.into())
            } else {
                Ok(Vec::new())
            }
        }
    })
    .await
    .expect("session listing");
    let entries = output.result.as_array().expect("session entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["conflictState"]["kind"], "unavailable");
    assert_eq!(entries[1]["conflictState"]["kind"], "ready");
    assert!(output.text.contains("(unavailable)"));
    assert!(output.text.contains("(ready to continue)"));
}

#[test]
fn session_listing_preserves_a_paused_session_beside_an_unavailable_linked_worktree() {
    let fixture = Fixture::new();
    let target = fixture.conflict();
    let (exit, paused) = fixture.run("merge", target);
    assert_eq!(exit, 5, "{paused}");
    let healthy = fixture.sessions();
    let linked_path = fixture._directory.path().join(UNAVAILABLE_WORKTREE);
    let base = fixture.repository.find_commit(fixture.base).expect("base commit");
    let branch =
        fixture.repository.branch(UNAVAILABLE_WORKTREE, &base, false).expect("linked branch");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture
        .repository
        .worktree(UNAVAILABLE_WORKTREE, &linked_path, Some(&options))
        .expect("linked worktree");
    let marker = fixture
        .repository
        .path()
        .join("worktrees")
        .join(UNAVAILABLE_WORKTREE)
        .join(INTEGRATION_MARKER);
    std::fs::write(
        marker,
        serde_json::to_vec(&json!({
            "version": INTEGRATION_MARKER_VERSION,
            "request": {
                "sourceRef": FEATURE,
                "targetRef": UNAVAILABLE_BRANCH,
                "expectedSourceOid": fixture.source.to_string(),
                "expectedTargetOid": fixture.base.to_string(),
                "operation": "merge"
            }
        }))
        .expect("marker JSON"),
    )
    .expect("session marker");
    std::fs::remove_dir_all(&linked_path).expect("linked directory removal");

    let (sessions_exit, reply) = json_in(&fixture.path, ["branch", "integrate", "sessions"]);
    assert_eq!(sessions_exit, 0, "{reply}");
    let entries = reply["result"].as_array().expect("session entries");
    assert_eq!(entries.len(), EXPECTED_SESSION_COUNT);
    let available = entries
        .iter()
        .find(|entry| entry["worktreePath"] == healthy["worktreePath"])
        .expect("healthy entry");
    assert_eq!(available["conflictState"]["kind"], "conflicted");
    let unavailable = entries
        .iter()
        .find(|entry| entry["worktreePath"] == linked_path.to_str().expect("linked path"))
        .expect("unavailable entry");
    assert_eq!(unavailable["unavailableReason"], "missing");
    assert_eq!(unavailable["conflictState"]["kind"], "unavailable");
    assert_eq!(unavailable["request"]["targetRef"], UNAVAILABLE_BRANCH);
    let healthy_session = serde_json::to_string(&healthy).expect("healthy session JSON");
    let (conflicts_exit, conflicts) = session_command(&fixture, "conflicts", &healthy_session);
    assert_eq!(conflicts_exit, 0, "{conflicts}");
    assert_eq!(conflicts["result"].as_array().expect("healthy conflicts").len(), 1);
}

#[test]
fn branch_integration_empty_resolution_reports_no_resolved_paths() {
    let fixture = Fixture::new();
    let target = fixture.conflict();
    let (exit, paused) = fixture.run("merge", target);
    assert_eq!(exit, 5, "{paused}");
    let session = fixture.session_json();
    let human = gv_in(
        &fixture.path,
        ["branch", "integrate", "resolve", "--session-json", &session, "--resolutions-json", "[]"],
    );
    assert_eq!(human.status.code(), Some(0));
    let text = String::from_utf8(human.stdout).expect("resolution output");
    assert!(text.contains("Resolved paths: none"), "{text}");
    assert!(!text.contains("conflicts resolved"), "{text}");
    let (conflicts_exit, conflicts) = session_command(&fixture, "conflicts", &session);
    assert_eq!(conflicts_exit, 0, "{conflicts}");
    assert_eq!(conflicts["result"].as_array().expect("conflicts").len(), 1);
}

#[test]
fn branch_integration_merge_conflict_can_be_aborted() {
    let fixture = Fixture::new();
    let target = fixture.conflict();
    let (exit, paused) = fixture.run("merge", target);
    assert_eq!(exit, 5, "{paused}");
    let session = fixture.session_json();
    let (abort_exit, aborted) = session_command(&fixture, "abort-merge", &session);
    assert_eq!(abort_exit, 0, "{aborted}");
    assert_eq!(aborted["result"]["state"], "aborted");
    assert_eq!(fixture.repository.refname_to_id(MAIN).expect("target tip"), target);
    assert_eq!(fixture.repository.state(), git2::RepositoryState::Clean);
}

#[test]
fn branch_integration_rebase_pause_can_be_resolved_and_continued() {
    let fixture = Fixture::new();
    let target = fixture.conflict();
    let (exit, paused) = fixture.run("rebase", target);
    assert_eq!(exit, 5, "{paused}");
    assert_eq!(paused["result"]["kind"], "conflicted");
    let session = fixture.session_json();
    let (conflicts_exit, conflicts) = session_command(&fixture, "conflicts", &session);
    assert_eq!(conflicts_exit, 0, "{conflicts}");
    assert_eq!(conflicts["result"].as_array().expect("conflicts").len(), 1);
    let resolution = json!([{"path": FILE, "choice": {"kind": "theirs"}}]).to_string();
    let (resolved_exit, resolved) = json_in(
        &fixture.path,
        [
            "branch",
            "integrate",
            "resolve",
            "--session-json",
            &session,
            "--resolutions-json",
            &resolution,
        ],
    );
    assert_eq!(resolved_exit, 0, "{resolved}");
    let (continue_exit, applied) = session_command(&fixture, "continue-rebase", &session);
    assert_eq!(continue_exit, 0, "{applied}");
    assert_eq!(applied["result"]["kind"], "applied");
    assert_eq!(fixture.repository.refname_to_id(MAIN).expect("main tip"), target);
}

#[test]
fn branch_integration_rebase_pause_can_be_aborted() {
    let fixture = Fixture::new();
    let target = fixture.conflict();
    let (exit, paused) = fixture.run("rebase", target);
    assert_eq!(exit, 5, "{paused}");
    let session = fixture.session_json();
    let (abort_exit, aborted) = session_command(&fixture, "abort-rebase", &session);
    assert_eq!(abort_exit, 0, "{aborted}");
    assert_eq!(aborted["result"]["state"], "aborted");
    assert_eq!(fixture.repository.refname_to_id(FEATURE).expect("feature tip"), fixture.source);
    assert_eq!(fixture.repository.refname_to_id(MAIN).expect("main tip"), target);
}
