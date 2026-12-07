use git_engine::{MergeStatus, continue_merge, get_merge_conflicts, start_merge};
use git2::{Index, Repository, RepositoryState, build::CheckoutBuilder};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const PATH: &str = "sample.rs";
const BRANCH: &str = "theirs";
const CORPUS: &str = "tests/fixtures/stack_restack_source";
const OVERSIZED_PADDING_BYTES: usize = 2 * 1024 * 1024;
const OVERSIZED_MERGE_HEAD_BYTES: usize = 65 * 1024;
const MERGE_HOOK_STDOUT: &str = "pre-merge-commit stdout failure reason";
const MERGE_HOOK_STDERR: &str = "pre-merge-commit stderr failure reason";
const OVERSIZED_HOOK_STDOUT_CHARS: usize = 4097;
const OVERSIZED_CLEANUP_RECORD_BYTES: u64 = 64 * 1024 + 1;
const MERGE_CLEANUP_RECORD: &str = "gitvane-merge-cleanup.json";
const CLEANUP_RECORD_TOO_LARGE: &str = "merge cleanup record exceeds its bound";
const MERGE_MESSAGE_FILE: &str = "MERGE_MSG";
const MERGE_MESSAGE_LINK: &str = "MERGE_MSG.link";
const MERGE_MESSAGE_SEEN: &str = "merge-message-seen";
const REPLACEMENT_MESSAGE: &str = "replacement merge message\n";
const START_MERGE_HOOK_PATH: &str = "hooks/pre-merge-commit";
const CONTINUE_MERGE_HOOK_PATH: &str = "hooks/pre-commit";
const HOOK_FAILURE: &str = "pre-commit hook refused";
const RESTORE_FAILURE: &str = "MERGE_MSG restore failed: ";
const RESOLVED_CONTENT: &str = "fn resolved() {}\n";

#[test]
fn oversized_sparse_merge_cleanup_record_is_rejected_before_json_parsing() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let record = std::fs::File::create(repository.path().join(MERGE_CLEANUP_RECORD)).unwrap();
    record.set_len(OVERSIZED_CLEANUP_RECORD_BYTES).unwrap();

    let result = git_engine::read_merge_cleanup_record(directory.path().to_str().unwrap());
    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason }) if reason == CLEANUP_RECORD_TOO_LARGE
    ));
}

fn refreshed_index(repo: &Repository) -> Index {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index
}

fn commit_file_at(repo: &Repository, path: &str, content: &str) {
    let workdir = repo.workdir().unwrap();
    std::fs::write(workdir.join(path), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("merge fixture", "merge@example.invalid").unwrap();
    let parents = match repo.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let parent_refs = parents.iter().collect::<Vec<_>>();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parent_refs).unwrap();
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
    scenario_contents_at(PATH, base_content, our_content, their_content)
}

fn scenario_contents_at(
    path: &str,
    base_content: &str,
    our_content: &str,
    their_content: &str,
) -> (tempfile::TempDir, Repository) {
    let temp = tempfile::tempdir().unwrap();
    let repo = Repository::init(temp.path()).unwrap();
    commit_file_at(&repo, path, base_content);
    let original_head = repo.head().unwrap().name().unwrap().to_owned();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch(BRANCH, &base, false).unwrap();
    commit_file_at(&repo, path, our_content);
    repo.set_head(&format!("refs/heads/{BRANCH}")).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_file_at(&repo, path, their_content);
    repo.set_head(&original_head).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    drop(base);
    (temp, repo)
}

#[test]
fn continue_merge_applies_selected_structural_policy_to_remaining_conflicts() {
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
fn failed_merge_hook_preserves_stderr_after_oversized_stdout() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    repo.config().unwrap().set_str("user.name", "Merge Fixture").unwrap();
    repo.config().unwrap().set_str("user.email", "merge@example.invalid").unwrap();
    commit_file_at(&repo, "base.txt", "base\n");
    let original_head = repo.head().unwrap().name().unwrap().to_owned();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch(BRANCH, &base, false).unwrap();
    commit_file_at(&repo, "ours.txt", "ours\n");
    repo.set_head(&format!("refs/heads/{BRANCH}")).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_file_at(&repo, "theirs.txt", "theirs\n");
    repo.set_head(&original_head).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    let hook = repo.path().join(START_MERGE_HOOK_PATH);
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\nprintf '%s\\n' '{MERGE_HOOK_STDOUT}'\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{MERGE_HOOK_STDERR}' >&2\nexit 1\n",
            "x".repeat(OVERSIZED_HOOK_STDOUT_CHARS)
        ),
    )
        .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("hook refuses merge commit");
    match error {
        shared_errors::Error::Git { detail, .. } => {
            assert!(detail.contains(MERGE_HOOK_STDOUT), "{detail}");
            assert!(detail.contains(MERGE_HOOK_STDERR), "{detail}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn structural_checkout_uses_exact_paths_with_special_prefixes() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(CORPUS).join("rs_adjacent_functions");
    let source = |side: &str| std::fs::read_to_string(fixture.join(format!("{side}.rs"))).unwrap();
    let expected = std::fs::read(fixture.join("expected.rs")).unwrap();
    for path in ["!sample.rs", "#sample.rs"] {
        let (directory, repo) =
            scenario_contents_at(path, &source("base"), &source("ours"), &source("theirs"));
        let outcome = start_merge(
            directory.path().to_str().unwrap(),
            BRANCH,
            false,
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .unwrap();
        assert!(matches!(outcome.status, MergeStatus::Paused), "{path}");
        assert_eq!(outcome.structurally_resolved_paths, vec![path.to_owned()], "{path}");
        assert!(!refreshed_index(&repo).has_conflicts(), "{path}");
        assert_eq!(std::fs::read(directory.path().join(path)).unwrap(), expected, "{path}");
    }
}

#[test]
fn oversized_merge_head_metadata_is_rejected() {
    let (directory, repo) = scenario("rs_adjacent_functions");
    let outcome = start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(!outcome.structurally_resolved_paths.is_empty());
    std::fs::write(repo.path().join("MERGE_HEAD"), "x".repeat(OVERSIZED_MERGE_HEAD_BYTES)).unwrap();
    let result = git_engine::structurally_resolved_merge_paths(directory.path().to_str().unwrap());
    assert!(matches!(
        result,
        Err(shared_errors::Error::OutputLimitExceeded { operation: "merge", .. })
    ));
    let candidate = git_engine::merge_cleanup_candidate(directory.path().to_str().unwrap());
    assert!(matches!(
        candidate,
        Err(shared_errors::Error::Validation { reason })
            if reason == "MERGE_HEAD exceeds its bound"
    ));
}

#[test]
fn merge_status_prefers_local_source_when_remote_tracking_ref_shares_its_tip() {
    let (directory, repo) = scenario("rs_adjacent_functions");
    let source = repo.find_branch(BRANCH, git2::BranchType::Local).unwrap();
    let source_oid = source.get().target().unwrap();
    repo.reference("refs/remotes/origin/theirs", source_oid, false, "fixture remote tracking ref")
        .unwrap();

    start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();

    let status = git_engine::get_repository_status(directory.path().to_str().unwrap()).unwrap();
    assert_eq!(
        status.merge_state.unwrap().source_ref.as_deref(),
        Some(source.get().name().unwrap())
    );
}

#[test]
fn independent_functions_resolve_only_when_enabled() {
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
    let result = std::process::Command::new("git")
        .arg("-C")
        .arg(stock_dir.path())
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
fn enabled_structural_policy_resolves_independent_functions() {
    let (directory, repo) = scenario("rs_adjacent_functions");

    let outcome = start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();

    assert!(matches!(outcome.status, MergeStatus::Paused));
    assert!(!refreshed_index(&repo).has_conflicts());
}

#[test]
fn same_entity_edit_remains_conflicted() {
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

#[test]
fn oversized_file_remains_conflicted() {
    let padding = format!("//{}\n", "x".repeat(OVERSIZED_PADDING_BYTES));
    let source = |side: &str| {
        let directory =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(CORPUS).join("rs_adjacent_functions");
        format!(
            "{}{}",
            std::fs::read_to_string(directory.join(format!("{side}.rs"))).unwrap(),
            padding
        )
    };
    let (directory, repo) = scenario_contents(&source("base"), &source("ours"), &source("theirs"));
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
    assert!(refreshed_index(&repo).has_conflicts());
}

#[test]
fn unparsable_file_remains_conflicted() {
    let (directory, repo) = scenario("rs_adjacent_functions");
    let workdir = repo.workdir().unwrap();
    std::fs::write(workdir.join(PATH), "fn broken( {\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(PATH)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let signature = git2::Signature::now("merge fixture", "merge@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "broken", &tree, &[&parent]).unwrap();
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
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(PATH)).unwrap();
    index.write().unwrap();
    assert!(!refreshed_index(&repo).has_conflicts());
    ResolvedMerge { directory, repo }
}

#[test]
fn continue_merge_reports_both_merge_and_restore_failures() {
    let merge = resolved_merge();
    merge.install_hook(&format!(
        "rm -f \"$GIT_DIR/{MERGE_MESSAGE_FILE}\"\nmkdir \"$GIT_DIR/{MERGE_MESSAGE_FILE}\"\necho {HOOK_FAILURE} >&2"
    ));

    let error = merge.continue_with_replacement().expect_err("hook refuses merge commit");

    match error {
        shared_errors::Error::Git { detail, .. } => {
            assert!(detail.contains(HOOK_FAILURE), "{detail}");
            assert!(detail.contains(RESTORE_FAILURE), "{detail}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn continue_merge_replaces_merge_message_atomically_and_restores_it_on_failure() {
    let merge = resolved_merge();
    let message_path = merge.repo.path().join(MERGE_MESSAGE_FILE);
    let original = std::fs::read(&message_path).unwrap();
    std::fs::hard_link(&message_path, merge.repo.path().join(MERGE_MESSAGE_LINK)).unwrap();
    merge.install_hook(&format!(
        "cat \"$GIT_DIR/{MERGE_MESSAGE_LINK}\" > \"$GIT_DIR/{MERGE_MESSAGE_SEEN}\"\necho {HOOK_FAILURE} >&2"
    ));
    let entries_before = merge.git_directory_entries();

    let error = merge.continue_with_replacement().expect_err("hook refuses merge commit");

    assert!(matches!(error, shared_errors::Error::Git { .. }));
    assert_eq!(std::fs::read(merge.repo.path().join(MERGE_MESSAGE_SEEN)).unwrap(), original);
    assert_eq!(std::fs::read(&message_path).unwrap(), original);
    let mut entries_after = merge.git_directory_entries();
    assert!(entries_after.remove(std::ffi::OsStr::new(MERGE_MESSAGE_SEEN)));
    assert_eq!(entries_after, entries_before);
}
