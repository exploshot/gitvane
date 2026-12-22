#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::RebaseAction;
use tempfile::TempDir;
use test_support::{commit_path, signature};

const HOOK_MODE: u32 = 0o755;
const HOOKS_CONFIG: &str = "core.hooksPath";
const HOOKS_DIRECTORY: &str = "hooks-custom";
const RELATIVE_HOOKS_DIRECTORY: &str = ".git/hooks-custom";
const USER_NAME_CONFIG: &str = "user.name";
const USER_EMAIL_CONFIG: &str = "user.email";
const USER_NAME: &str = "Hook fixture";
const USER_EMAIL: &str = "hooks@example.test";
const PRE_REBASE: &str = "pre-rebase";
const POST_REWRITE: &str = "post-rewrite";
const REFERENCE_TRANSACTION: &str = "reference-transaction";
const SESSION_FILE: &str = ".git/ngg-rebase-session.json";
const SESSION_LIMIT_BYTES: usize = 4 * 1024 * 1024;
const OLD_SESSION_RESERVE_BYTES: usize = 256;
const EXTRA_COMMITS_FOR_SIZE_TEST: usize = 4;
const EXPECTED_SIZE_TEST_STEPS: usize = 6;
const OVERSIZED_REBASE_STDERR_BYTES: usize = 131072;
const HOOKS_CONFIG_OUTPUT_LIMIT_BYTES: usize = 64 * 1024;
const OVERSIZED_HOOKS_PATH_BYTES: usize = HOOKS_CONFIG_OUTPUT_LIMIT_BYTES + 1;
const REBASE_REFLOG: &str = "rebase (finish): apply sequencer result";

struct Fixture {
    directory: TempDir,
    repository: Repository,
    upstream: Oid,
    original: Vec<Oid>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        let base = commit(&repository, "base", "base.txt", "base\n");
        let first = commit(&repository, "first", "first.txt", "first\n");
        let second = commit(&repository, "second", "second.txt", "second\n");
        let source_branch = repository.head().unwrap().name().unwrap().to_owned();
        repository.reference("refs/heads/upstream", base, false, "fixture").unwrap();
        repository.set_head("refs/heads/upstream").unwrap();
        repository.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
        let upstream = commit(&repository, "upstream", "upstream.txt", "upstream\n");
        repository.set_head(&source_branch).unwrap();
        repository.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
        let hooks = repository.path().join(HOOKS_DIRECTORY);
        fs::create_dir(&hooks).unwrap();
        repository.config().unwrap().set_str(HOOKS_CONFIG, hooks.to_str().unwrap()).unwrap();
        repository.config().unwrap().set_str(USER_NAME_CONFIG, USER_NAME).unwrap();
        repository.config().unwrap().set_str(USER_EMAIL_CONFIG, USER_EMAIL).unwrap();
        Self { directory, repository, upstream, original: vec![first, second] }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn plan(&self) -> shared_types::RebasePlan {
        git_engine::build_rebase_plan(
            self.path(),
            &self.upstream.to_string(),
            &self.original[1].to_string(),
        )
        .unwrap()
    }

    fn hook(&self, name: &str, script: &str) {
        let path = self.repository.path().join(HOOKS_DIRECTORY).join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(HOOK_MODE)).unwrap();
    }
}

#[test]
fn caller_hooks_path_rejects_oversized_config_output() {
    let fixture = Fixture::new();
    let plan = fixture.plan();
    let oversized_path = "x".repeat(OVERSIZED_HOOKS_PATH_BYTES);
    fixture.repository.config().unwrap().set_str(HOOKS_CONFIG, &oversized_path).unwrap();

    let error = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::HonourCaller,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Error::OutputLimitExceeded {
            operation: "resolve_hooks_path",
            limit: HOOKS_CONFIG_OUTPUT_LIMIT_BYTES,
        }
    ));
}

fn commit(repository: &Repository, message: &str, path: &str, contents: &str) -> Oid {
    commit_path(repository, path, contents, message, &signature(USER_NAME, USER_EMAIL))
}

#[test]
fn pre_rebase_receives_upstream_and_can_refuse_without_mutating_source() {
    let fixture = Fixture::new();
    let observed = fixture.repository.path().join("pre-observed");
    fixture.hook(
        PRE_REBASE,
        &format!("printf '%s\\n' \"$#\" \"$1\" \"$GIT_DIR\" > '{}'\nexit 1", observed.display()),
    );
    let head = fixture.repository.head().unwrap().target().unwrap();
    let result = git_engine::execute_rebase_plan(
        fixture.path(),
        fixture.plan(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(matches!(result, Err(Error::Rebase { .. })));
    assert_eq!(fixture.repository.head().unwrap().target(), Some(head));
    let lines = fs::read_to_string(observed).unwrap();
    let fields: Vec<_> = lines.lines().collect();
    assert_eq!(fields[0], "1");
    assert_eq!(fields[1], fixture.upstream.to_string());
    assert_eq!(Path::new(fields[2]), fixture.repository.path());
}

#[test]
fn rejected_reference_transaction_leaves_the_checkout_and_allows_a_new_rebase() {
    let fixture = Fixture::new();
    fixture.hook(
        REFERENCE_TRANSACTION,
        "grep refs/heads/ > /dev/null && [ \"$1\" = prepared ] && exit 1\nexit 0",
    );
    let head = fixture.repository.head().unwrap().target();
    let rebase = || {
        git_engine::execute_rebase_plan(
            fixture.path(),
            fixture.plan(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
    };

    assert!(matches!(rebase(), Err(Error::ReferenceTransactionHookRejected { .. })));

    let rebased_file = fixture.directory.path().join("upstream.txt");
    assert_eq!(fixture.repository.head().unwrap().target(), head);
    assert!(!rebased_file.exists());
    assert!(fixture.repository.statuses(None).unwrap().is_empty());
    fs::remove_file(fixture.repository.path().join(HOOKS_DIRECTORY).join(REFERENCE_TRANSACTION))
        .unwrap();
    rebase().unwrap();
    assert!(rebased_file.exists());
}

#[test]
fn native_rebase_succeeds_when_stderr_exceeds_the_stream_limit() {
    let fixture = Fixture::new();
    fixture.hook(
        PRE_REBASE,
        &format!(
            "dd if=/dev/zero bs={OVERSIZED_REBASE_STDERR_BYTES} count=1 2>/dev/null | tr '\\000' x >&2\nexit 0"
        ),
    );
    let expected_head = fixture.repository.head().unwrap().target().unwrap().to_string();
    let result = git_engine::run_native_rebase(
        fixture.path(),
        &fixture.upstream.to_string(),
        &expected_head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(result.is_ok());
    assert_ne!(
        fixture.repository.head().unwrap().target(),
        Some(Oid::from_str(&expected_head).unwrap())
    );
}

#[test]
fn post_rewrite_receives_rebase_mapping_and_its_exit_does_not_fail_rebase() {
    let fixture = Fixture::new();
    let observed = fixture.repository.path().join("post-observed");
    fixture.hook(
        POST_REWRITE,
        &format!(
            "printf '%s\\n' \"$1\" > '{}'\ncat >> '{}'\nexit 1",
            observed.display(),
            observed.display()
        ),
    );
    let execution = git_engine::execute_rebase_plan(
        fixture.path(),
        fixture.plan(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(execution.pause.is_none());
    let lines = fs::read_to_string(observed).unwrap();
    let records: Vec<_> = lines.lines().collect();
    assert_eq!(records.len(), fixture.original.len() + 1);
    assert_eq!(records[0], "rebase");
    for (index, old) in fixture.original.iter().enumerate() {
        let pair: Vec<_> = records[index + 1].split(' ').collect();
        assert_eq!(pair.len(), 2);
        assert_eq!(pair[0], old.to_string());
        assert_ne!(pair[1], old.to_string());
        assert!(fixture.repository.find_commit(Oid::from_str(pair[1]).unwrap()).is_ok());
    }
}

#[test]
fn relative_hooks_path_runs_hooks_and_squash_maps_both_commits_to_final_oid() {
    let fixture = Fixture::new();
    fixture.repository.config().unwrap().set_str(HOOKS_CONFIG, RELATIVE_HOOKS_DIRECTORY).unwrap();
    let pre_observed = fixture.repository.path().join("relative-pre");
    let post_observed = fixture.repository.path().join("relative-post");
    fixture.hook(PRE_REBASE, &format!("printf '%s' \"$1\" > '{}'", pre_observed.display()));
    fixture.hook(POST_REWRITE, &format!("cat > '{}'", post_observed.display()));
    let mut plan = fixture.plan();
    plan.steps[1].action = RebaseAction::Squash;
    let execution = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(execution.pause.is_none());
    assert_eq!(fs::read_to_string(pre_observed).unwrap(), fixture.upstream.to_string());
    let observed = fs::read_to_string(post_observed).unwrap();
    let mappings: Vec<Vec<_>> = observed.lines().map(|line| line.split(' ').collect()).collect();
    assert_eq!(mappings.len(), fixture.original.len());
    assert_eq!(mappings[0][0], fixture.original[0].to_string());
    assert_eq!(mappings[1][0], fixture.original[1].to_string());
    assert_eq!(mappings[0][1], mappings[1][1]);
    assert_eq!(mappings[1][1], execution.sequencer_head_oid);
}

#[test]
fn version_two_edit_session_recovers_prior_rewrite_mappings() {
    let fixture = Fixture::new();
    let observed = fixture.repository.path().join("legacy-rewrite");
    fixture.hook(POST_REWRITE, &format!("cat > '{}'", observed.display()));
    let mut plan = fixture.plan();
    plan.steps[1].action = RebaseAction::Edit;
    let paused = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let pause = paused.pause.unwrap();
    let session_path = Path::new(&pause.sequencer_path).join(SESSION_FILE);
    let mut session: serde_json::Value =
        serde_json::from_slice(&fs::read(&session_path).unwrap()).unwrap();
    session.as_object_mut().unwrap().remove("rewritten");
    session.as_object_mut().unwrap().remove("post_rewrite_ran");
    fs::write(&session_path, serde_json::to_vec(&session).unwrap()).unwrap();

    let completed = git_engine::continue_rebase_plan(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(completed.pause.is_none());
    let mappings: Vec<Vec<_>> = fs::read_to_string(observed)
        .unwrap()
        .lines()
        .map(|line| line.split(' ').map(str::to_owned).collect())
        .collect();
    assert_eq!(mappings.len(), fixture.original.len());
    for (mapping, original) in mappings.iter().zip(&fixture.original) {
        assert_eq!(mapping[0], original.to_string());
        assert!(fixture.repository.find_commit(Oid::from_str(&mapping[1]).unwrap()).is_ok());
    }
}

#[test]
fn edit_pause_user_amend_maps_original_to_final_edit_commit() {
    let fixture = Fixture::new();
    let observed = fixture.repository.path().join("amended-rewrite");
    fixture.hook(POST_REWRITE, &format!("cat > '{}'", observed.display()));
    let mut plan = fixture.plan();
    plan.steps[0].action = RebaseAction::Edit;
    let pause = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap()
    .pause
    .unwrap();
    let sequencer = Repository::open(&pause.sequencer_path).unwrap();
    let generated = sequencer.head().unwrap().peel_to_commit().unwrap();
    let user_amended =
        generated.amend(Some("HEAD"), None, None, None, Some("user amended edit"), None).unwrap();
    assert_ne!(generated.id(), user_amended);

    let completed = git_engine::continue_rebase_plan(
        fixture.path(),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let final_commit = fixture
        .repository
        .find_commit(Oid::from_str(&completed.sequencer_head_oid).unwrap())
        .unwrap();
    let final_edit = final_commit.parent_id(0).unwrap();
    let mappings: Vec<Vec<_>> = fs::read_to_string(observed)
        .unwrap()
        .lines()
        .map(|line| line.split(' ').map(str::to_owned).collect())
        .collect();
    assert_eq!(mappings.len(), fixture.original.len());
    assert_eq!(mappings[0][0], fixture.original[0].to_string());
    assert_eq!(mappings[0][1], final_edit.to_string());
    assert_ne!(mappings[0][1], generated.id().to_string());
}

#[test]
fn oversized_rewrite_journal_is_rejected_before_replay() {
    let mut fixture = Fixture::new();
    for index in 0..EXTRA_COMMITS_FOR_SIZE_TEST {
        let oid = commit(
            &fixture.repository,
            &format!("extra {index}"),
            &format!("extra-{index}.txt"),
            "extra\n",
        );
        fixture.original.push(oid);
    }
    let head = fixture.original.last().unwrap();
    let mut plan = git_engine::build_rebase_plan(
        fixture.path(),
        &fixture.upstream.to_string(),
        &head.to_string(),
    )
    .unwrap();
    assert_eq!(plan.steps.len(), EXPECTED_SIZE_TEST_STEPS);
    plan.steps[0].action = RebaseAction::Reword;
    plan.steps[0].message = Some(String::new());
    let branch = fixture.repository.head().unwrap().name().unwrap().to_owned();
    let baseline = serde_json::json!({
        "version": 2,
        "publication_only": false,
        "reflog_message": REBASE_REFLOG,
        "source_branch": branch,
        "phase": "Replay",
        "source_git_dir": fixture.repository.path().canonicalize().unwrap(),
        "plan": plan.clone(),
        "next_step_index": 0,
        "applied_step_count": 0,
        "edit_commit_oid": head.to_string(),
        "aborted": false,
        "rewritten": [],
        "post_rewrite_ran": false,
    });
    let baseline_size = serde_json::to_vec(&baseline).unwrap().len();
    let padding = SESSION_LIMIT_BYTES - OLD_SESSION_RESERVE_BYTES - baseline_size;
    plan.steps[0].message = Some("a".repeat(padding));

    let result = git_engine::execute_rebase_plan(
        fixture.path(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(
        matches!(result, Err(Error::Rebase { detail, .. }) if detail.contains("storage budget"))
    );
    assert!(!fixture.repository.path().join("ngg-rebase-sequencers").exists());
}
