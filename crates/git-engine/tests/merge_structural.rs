use crate::common;
use git_engine::{MergeStatus, continue_merge, get_merge_conflicts, start_merge};
use git2::{Index, Repository, RepositoryState, build::CheckoutBuilder};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use test_support::commit_file_at;

const PATH: &str = "sample.rs";
const OPEN_PATH: &str = "open.rs";
const MOVED_PATH: &str = "foo";
const MOVED_BELOW_PATH: &str = "foo/a";
const MOVED_ASIDE_PATH: &str = "bar";
const BRANCH: &str = "theirs";
const CORPUS: &str = "tests/fixtures/stack_restack_source";
const MERGE_MESSAGE_FILE: &str = "MERGE_MSG";
const MERGE_MESSAGE_LINK: &str = "MERGE_MSG.link";
const MERGE_MESSAGE_SEEN: &str = "merge-message-seen";
const REPLACEMENT_MESSAGE: &str = "replacement merge message\n";
const CONTINUE_MERGE_HOOK_PATH: &str = "hooks/pre-commit";
const HOOK_FAILURE: &str = "pre-commit hook refused";
const REBASE_SESSION_FILE: &str = ".git/ngg-rebase-session.json";
const RESOLVED_CONTENT: &str = "fn resolved() {}\n";

fn refreshed_index(repo: &Repository) -> Index {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index
}

fn scenario(case: &str) -> (tempfile::TempDir, Repository) {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(CORPUS).join(case);
    let content = |side| std::fs::read_to_string(directory.join(format!("{side}.rs"))).unwrap();
    scenario_contents(&content("base"), &content("ours"), &content("theirs"))
}

fn scenario_contents(
    base_content: &str,
    our_content: &str,
    their_content: &str,
) -> (tempfile::TempDir, Repository) {
    let (temp, repo) = test_support::repository();
    commit_file_at(&repo, PATH, base_content);
    let original_head = repo.head().unwrap().name().unwrap().to_owned();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch(BRANCH, &base, false).unwrap();
    commit_file_at(&repo, PATH, our_content);
    repo.set_head(&format!("refs/heads/{BRANCH}")).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_file_at(&repo, PATH, their_content);
    repo.set_head(&original_head).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    drop(base);
    (temp, repo)
}

#[test]
fn continue_merge_applies_selected_structural_policy_to_remaining_conflicts() {
    common::configure_real_structural_helper();
    for (policy, expected_resolved) in [
        (git_engine::StructuralPolicy::Enabled, true),
        (git_engine::StructuralPolicy::Disabled, false),
    ] {
        let (directory, repo) = scenario("rs_adjacent_functions");
        let path = directory.path().to_str().unwrap();
        let started = start_merge(
            path,
            BRANCH,
            false,
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Disabled,
        )
        .unwrap();
        assert!(matches!(started.status, MergeStatus::Conflicted));
        assert!(refreshed_index(&repo).has_conflicts());

        let continued =
            continue_merge(path, None, git_engine::GitEnvironmentPolicy::ScrubInherited, policy)
                .unwrap();
        assert!(matches!(
            (expected_resolved, continued.status),
            (true, MergeStatus::Paused) | (false, MergeStatus::Conflicted)
        ));
        assert_eq!(continued.structurally_resolved_paths.len(), usize::from(expected_resolved));
        assert_eq!(refreshed_index(&repo).has_conflicts(), !expected_resolved);
        assert_eq!(repo.state(), RepositoryState::Merge);
        if expected_resolved {
            assert_eq!(continued.structurally_resolved_paths[0], PATH);
        }
    }
}

#[test]
fn independent_functions_resolve_only_when_enabled() {
    common::configure_real_structural_helper();
    let (enabled_dir, enabled) = scenario("rs_adjacent_functions");
    let outcome = start_merge(
        enabled_dir.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(matches!(outcome.status, MergeStatus::Paused));
    assert!(!refreshed_index(&enabled).has_conflicts());
    let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(CORPUS)
        .join("rs_adjacent_functions/expected.rs");
    assert_eq!(
        std::fs::read(enabled_dir.path().join(PATH)).unwrap(),
        std::fs::read(expected).unwrap()
    );
    assert_eq!(enabled.state(), RepositoryState::Merge);

    let (disabled_dir, disabled) = scenario("rs_adjacent_functions");
    let outcome = start_merge(
        disabled_dir.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap();
    assert!(matches!(outcome.status, MergeStatus::Conflicted));
    assert!(refreshed_index(&disabled).has_conflicts());
    let (stock_dir, stock) = scenario("rs_adjacent_functions");
    let result = test_support::git_command(stock_dir.path())
        .args(["merge", "--no-edit", BRANCH])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    let gv_stages = refreshed_index(&disabled)
        .conflicts()
        .unwrap()
        .map(|entry| entry.unwrap())
        .collect::<Vec<_>>();
    let stock_stages = refreshed_index(&stock)
        .conflicts()
        .unwrap()
        .map(|entry| entry.unwrap())
        .collect::<Vec<_>>();
    assert_eq!(gv_stages.len(), 1);
    assert_eq!(stock_stages.len(), 1);
    assert_eq!(
        gv_stages[0].ancestor.as_ref().unwrap().id,
        stock_stages[0].ancestor.as_ref().unwrap().id
    );
    assert_eq!(gv_stages[0].our.as_ref().unwrap().id, stock_stages[0].our.as_ref().unwrap().id);
    assert_eq!(gv_stages[0].their.as_ref().unwrap().id, stock_stages[0].their.as_ref().unwrap().id);
}

#[test]
fn same_entity_edit_remains_conflicted() {
    common::configure_real_structural_helper();
    let (directory, repo) = scenario_contents(
        "const VALUE: i32 = 1;\n",
        "const VALUE: i32 = 2;\n",
        "const VALUE: i32 = 3;\n",
    );
    let outcome = start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(matches!(outcome.status, MergeStatus::Conflicted));
    assert_eq!(get_merge_conflicts(directory.path().to_str().unwrap()).unwrap().len(), 1);
    assert!(refreshed_index(&repo).has_conflicts());
}

struct ResolvedMerge {
    directory: tempfile::TempDir,
    repo: Repository,
}

impl ResolvedMerge {
    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn install_hook(&self, body: &str) {
        let hook = self.repo.path().join(CONTINUE_MERGE_HOOK_PATH);
        std::fs::write(&hook, format!("#!/bin/sh\n{body}\nexit 1\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn continue_with_replacement(&self) -> Result<git_engine::MergeOutcome, shared_errors::Error> {
        continue_merge(
            self.path(),
            Some(REPLACEMENT_MESSAGE),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Disabled,
        )
    }

    fn git_directory_entries(&self) -> std::collections::BTreeSet<std::ffi::OsString> {
        std::fs::read_dir(self.repo.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect()
    }
}

fn resolved_merge() -> ResolvedMerge {
    let (directory, repo) = scenario("rs_adjacent_functions");
    repo.config().unwrap().set_str("user.name", "Merge Fixture").unwrap();
    repo.config().unwrap().set_str("user.email", "merge@example.invalid").unwrap();
    let started = start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap();
    assert!(matches!(started.status, MergeStatus::Conflicted));
    std::fs::write(directory.path().join(PATH), RESOLVED_CONTENT).unwrap();
    test_support::stage(&repo, PATH);
    assert!(!refreshed_index(&repo).has_conflicts());
    ResolvedMerge { directory, repo }
}

#[test]
fn continue_merge_replaces_merge_message_atomically_and_restores_it_on_failure() {
    let merge = resolved_merge();
    let message_path = merge.repo.path().join(MERGE_MESSAGE_FILE);
    let original = std::fs::read(&message_path).unwrap();
    std::fs::hard_link(&message_path, merge.repo.path().join(MERGE_MESSAGE_LINK)).unwrap();
    merge.install_hook(&format!(
        "cat \".git/{MERGE_MESSAGE_LINK}\" > \".git/{MERGE_MESSAGE_SEEN}\"\necho {HOOK_FAILURE} >&2"
    ));
    let entries_before = merge.git_directory_entries();

    let error = merge.continue_with_replacement().expect_err("hook refuses merge commit");

    assert!(matches!(
        error,
        shared_errors::Error::Commit { cause: shared_errors::CommitCause::HookRejected, .. }
    ));
    assert_eq!(std::fs::read(merge.repo.path().join(MERGE_MESSAGE_SEEN)).unwrap(), original);
    assert_eq!(std::fs::read(&message_path).unwrap(), original);
    let mut entries_after = merge.git_directory_entries();
    assert!(entries_after.remove(std::ffi::OsStr::new(MERGE_MESSAGE_SEEN)));
    assert_eq!(entries_after, entries_before);
}

#[test]
fn a_file_left_in_conflict_stays_when_another_resolves() {
    common::configure_real_structural_helper();
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join(CORPUS).join("rs_adjacent_functions");
    let content = |side| std::fs::read_to_string(cases.join(format!("{side}.rs"))).unwrap();
    let (directory, repo) = test_support::repository();
    commit_file_at(&repo, PATH, &content("base"));
    commit_file_at(&repo, OPEN_PATH, "const VALUE: i32 = 1;\n");
    let original_head = repo.head().unwrap().name().unwrap().to_owned();
    repo.branch(BRANCH, &repo.head().unwrap().peel_to_commit().unwrap(), false).unwrap();
    commit_file_at(&repo, PATH, &content("ours"));
    commit_file_at(&repo, OPEN_PATH, "const VALUE: i32 = 2;\n");
    repo.set_head(&format!("refs/heads/{BRANCH}")).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_file_at(&repo, PATH, &content("theirs"));
    commit_file_at(&repo, OPEN_PATH, "const VALUE: i32 = 3;\n");
    repo.set_head(&original_head).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();

    let outcome = start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();

    assert_eq!(outcome.structurally_resolved_paths, [PATH]);
    let open = std::fs::read_to_string(directory.path().join(OPEN_PATH)).unwrap();
    assert!(open.contains("<<<<<<<"), "{open}");
    assert!(refreshed_index(&repo).has_conflicts());
}

#[test]
fn continue_merge_keeps_a_file_edited_by_hand() {
    common::configure_real_structural_helper();
    let (directory, repo) = scenario("rs_adjacent_functions");
    let path = directory.path().to_str().unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    start_merge(path, BRANCH, false, None, environment, git_engine::StructuralPolicy::Disabled)
        .unwrap();
    std::fs::write(directory.path().join(PATH), RESOLVED_CONTENT).unwrap();

    let continued =
        continue_merge(path, None, environment, git_engine::StructuralPolicy::Enabled).unwrap();

    assert!(continued.structurally_resolved_paths.is_empty());
    assert_eq!(std::fs::read_to_string(directory.path().join(PATH)).unwrap(), RESOLVED_CONTENT);
    assert!(refreshed_index(&repo).has_conflicts());
}

fn commit_move(repo: &Repository, to: &str, sample: &str) {
    let workdir = repo.workdir().unwrap();
    let content = std::fs::read_to_string(workdir.join(MOVED_PATH)).unwrap();
    std::fs::remove_file(workdir.join(MOVED_PATH)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(MOVED_PATH)).unwrap();
    index.write().unwrap();
    std::fs::create_dir_all(workdir.join(to).parent().unwrap()).unwrap();
    std::fs::write(workdir.join(to), content).unwrap();
    test_support::stage(repo, to);
    commit_file_at(repo, PATH, sample);
}

#[test]
fn a_conflicted_name_that_became_a_directory_does_not_end_the_merge() {
    common::configure_real_structural_helper();
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join(CORPUS).join("rs_adjacent_functions");
    let content = |side| std::fs::read_to_string(cases.join(format!("{side}.rs"))).unwrap();
    let (directory, repo) = test_support::repository();
    commit_file_at(&repo, PATH, &content("base"));
    commit_file_at(&repo, MOVED_PATH, "const MOVED: i32 = 1;\n");
    let original_head = repo.head().unwrap().name().unwrap().to_owned();
    repo.branch(BRANCH, &repo.head().unwrap().peel_to_commit().unwrap(), false).unwrap();
    commit_move(&repo, MOVED_BELOW_PATH, &content("ours"));
    repo.set_head(&format!("refs/heads/{BRANCH}")).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force().remove_untracked(true))).unwrap();
    commit_move(&repo, MOVED_ASIDE_PATH, &content("theirs"));
    repo.set_head(&original_head).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force().remove_untracked(true))).unwrap();

    let outcome = start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();

    assert!(matches!(outcome.status, MergeStatus::Conflicted));
    assert_eq!(outcome.structurally_resolved_paths, [PATH]);
}

#[test]
fn continue_rebase_keeps_a_file_edited_by_hand() {
    common::configure_real_structural_helper();
    let (directory, repo) = scenario("rs_adjacent_functions");
    repo.config().unwrap().set_str("user.name", "Rebase Fixture").unwrap();
    repo.config().unwrap().set_str("user.email", "rebase@example.invalid").unwrap();
    let path = directory.path().to_str().unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let upstream = repo.revparse_single(BRANCH).unwrap().id().to_string();
    let head = repo.head().unwrap().target().unwrap().to_string();
    let plan = git_engine::build_rebase_plan(path, &upstream, &head).unwrap();
    let stopped = git_engine::execute_rebase_plan(
        path,
        plan,
        environment,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap_err();
    let shared_errors::Error::RebaseConflict { sequencer_path, .. } = stopped else {
        panic!("expected a conflict, got {stopped:?}");
    };
    std::fs::write(sequencer_path.join(PATH), RESOLVED_CONTENT).unwrap();
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(sequencer_path.join(REBASE_SESSION_FILE)).unwrap())
            .unwrap();
    let pause = shared_types::RebasePause {
        sequencer_path: sequencer_path.to_str().unwrap().to_owned(),
        edit_commit_oid: state["edit_commit_oid"].as_str().unwrap().to_owned(),
        next_step_index: state["next_step_index"].as_u64().unwrap().try_into().unwrap(),
    };

    let error = git_engine::continue_rebase_plan(
        path,
        pause,
        environment,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(matches!(error, shared_errors::Error::RebaseConflict { .. }), "{error:?}");
    assert_eq!(std::fs::read_to_string(sequencer_path.join(PATH)).unwrap(), RESOLVED_CONTENT);
}

#[test]
fn continue_native_rebase_keeps_a_file_edited_by_hand() {
    common::configure_real_structural_helper();
    let (directory, repo) = scenario("rs_adjacent_functions");
    let root = directory.path();
    test_support::configure_identity(&repo, "Rebase Fixture", "rebase@example.invalid");
    let path = root.to_str().unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let upstream = repo.revparse_single(BRANCH).unwrap().id().to_string();
    let head = repo.head().unwrap().target().unwrap().to_string();
    git_engine::run_native_rebase(
        path,
        &upstream,
        &head,
        environment,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap_err();
    std::fs::write(root.join(PATH), RESOLVED_CONTENT).unwrap();

    let error = git_engine::continue_native_rebase(
        path,
        environment,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(matches!(error, shared_errors::Error::RebaseConflict { .. }), "{error:?}");
    assert_eq!(std::fs::read_to_string(root.join(PATH)).unwrap(), RESOLVED_CONTENT);
}

#[test]
fn a_recorded_resolution_is_not_replaced_by_a_structural_one() {
    common::configure_real_structural_helper();
    let (directory, repo) = scenario("rs_adjacent_functions");
    let root = directory.path();
    test_support::configure_identity(&repo, "Rebase Fixture", "rebase@example.invalid");
    test_support::git(root, &["config", "rerere.enabled", "true"]);
    let stopped = test_support::git_command(root).args(["merge", BRANCH]).output().unwrap();
    assert!(!stopped.status.success());
    std::fs::write(root.join(PATH), RESOLVED_CONTENT).unwrap();
    test_support::git(root, &["commit", "-qam", "resolved"]);
    test_support::git(root, &["reset", "-q", "--hard", "HEAD~1"]);
    let upstream = repo.revparse_single(BRANCH).unwrap().id().to_string();
    let head = repo.head().unwrap().target().unwrap().to_string();

    git_engine::run_native_rebase(
        root.to_str().unwrap(),
        &upstream,
        &head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert_eq!(std::fs::read_to_string(root.join(PATH)).unwrap(), RESOLVED_CONTENT);
}

#[test]
fn a_structural_resolution_runs_the_filter_program_and_a_failing_one_keeps_the_conflict() {
    common::configure_real_structural_helper();
    let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(CORPUS)
        .join("rs_adjacent_functions/expected.rs");
    let expected = std::fs::read_to_string(expected).unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    for fails in [false, true] {
        let (directory, repo) = scenario("rs_adjacent_functions");
        let path = directory.path().to_str().unwrap();
        start_merge(path, BRANCH, false, None, environment, git_engine::StructuralPolicy::Disabled)
            .unwrap();
        test_support::configure_upper_filter(&repo, PATH);
        if fails {
            test_support::break_upper_filter(&repo);
        }
        let stopped = std::fs::read_to_string(directory.path().join(PATH)).unwrap();

        let continued =
            continue_merge(path, None, environment, git_engine::StructuralPolicy::Enabled);

        let content = std::fs::read_to_string(directory.path().join(PATH)).unwrap();
        if fails {
            let failed = continued.unwrap_err();
            assert!(failed.to_string().contains("filter 'upper'"), "{failed}");
            assert!(refreshed_index(&repo).has_conflicts());
            assert_eq!(content, stopped);
        } else {
            continued.unwrap();
            assert_eq!(content, expected.to_ascii_uppercase());
        }
    }
}
