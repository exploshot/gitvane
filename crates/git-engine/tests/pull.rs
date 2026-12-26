use crate::common;
use test_support::commit_child_tree;

use common::{
    bare_remote::{BareRemoteFixture, MAIN_REF, REMOTE_CONTENT, TRACKED_FILE, TRACKING_REF},
    commit_all, write_file,
};
use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use shared_errors::{Error, RebasedLeft, Result};
use shared_types::{PullPolicy, PullRefusalReason, PullRequest, PullStatus};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

const COMMITTER_NAME: &str = "Pull fixture";
const COMMITTER_EMAIL: &str = "pull@example.test";
const CALLER_PULL_REBASE_CASE: &str = "GITVANE_CALLER_PULL_REBASE_CASE";
const CALLER_PULL_UPSTREAM_CASE: &str = "GITVANE_CALLER_PULL_UPSTREAM_CASE";
const LOCAL_MERGE_KEY: &str = "branch.main.merge";

#[test]
fn caller_pull_upstream_and_refspec_match_stock_git() {
    const SIDE_REF: &str = "refs/heads/side";
    const SIDE_TRACKING: &str = "refs/remotes/caller/side";
    const SIDE_REFSPEC: &str = "+refs/heads/side:refs/remotes/caller/side";
    if std::env::var_os(CALLER_PULL_UPSTREAM_CASE).is_none() {
        let output = test_support::test_process(&test_support::this_test())
            .arg("--nocapture")
            .env(CALLER_PULL_UPSTREAM_CASE, "1")
            .env("GIT_CONFIG_COUNT", "4")
            .env("GIT_CONFIG_KEY_0", "branch.main.remote")
            .env("GIT_CONFIG_VALUE_0", "caller")
            .env("GIT_CONFIG_KEY_1", "branch.main.merge")
            .env("GIT_CONFIG_VALUE_1", SIDE_REF)
            .env("GIT_CONFIG_KEY_2", "remote.caller.url")
            .env("GIT_CONFIG_VALUE_2", "placeholder")
            .env("GIT_CONFIG_KEY_3", "remote.caller.fetch")
            .env("GIT_CONFIG_VALUE_3", SIDE_REFSPEC)
            .output()
            .unwrap();
        test_support::assert_one_test_ran(&output);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-pull-upstream");
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_2", fixture.remote.path()) };
    let stock_path = fixture.root().join("stock-pull-upstream");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    for repository in [&fixture.local, &stock] {
        repository.config().unwrap().remove(LOCAL_MERGE_KEY).unwrap();
    }
    let advanced = fixture.advance_remote();
    fixture.remote.reference(SIDE_REF, advanced, true, "fixture").unwrap();
    let stock_output =
        test_support::git_command(&stock_path).args(["pull", "--ff-only"]).output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let outcome = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::HonourCaller,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(outcome.status, PullStatus::FastForwarded);
    assert_eq!(outcome.remote_name.as_deref(), Some("caller"));
    assert_eq!(
        fixture.local.refname_to_id(MAIN_REF).unwrap(),
        stock.refname_to_id(MAIN_REF).unwrap()
    );
    assert_eq!(
        fixture.local.refname_to_id(SIDE_TRACKING).unwrap(),
        stock.refname_to_id(SIDE_TRACKING).unwrap()
    );
}

#[test]
fn caller_pull_rebase_merges_selects_rebase_like_git() {
    if std::env::var_os(CALLER_PULL_REBASE_CASE).is_none() {
        let output = test_support::test_process(&test_support::this_test())
            .arg("--nocapture")
            .env(CALLER_PULL_REBASE_CASE, "1")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "pull.rebase")
            .env("GIT_CONFIG_VALUE_0", "merges")
            .output()
            .unwrap();
        test_support::assert_one_test_ran(&output);
        return;
    }
    let fixture = BareRemoteFixture::new("caller-pull-rebase-merges");
    let stock = test_support::git_command(path(&fixture))
        .args(["config", "--get", "pull.rebase"])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{stock:?}");
    assert_eq!(stock.stdout, b"merges\n");
    assert_eq!(
        git_engine::configured_pull_policy(
            path(&fixture),
            None,
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )
        .unwrap(),
        Some(PullPolicy::Rebase)
    );
}

#[derive(Default)]
pub(crate) struct Credentials(AtomicUsize);
impl CredentialSource for Credentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::MissingCredential { host: request.remote().host().into(), username: None })
    }
}
fn path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}
fn pull(fixture: &BareRemoteFixture, policy: PullPolicy) -> shared_types::PullOutcome {
    git_engine::pull_branch(
        path(fixture),
        &PullRequest { target: None, expected_branch: None, policy },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap()
}

#[test]
fn pull_merge_conflict_aborts_and_lists_the_conflicted_path() {
    let fixture = BareRemoteFixture::new("pull-merge-conflict");
    let (local, _remote) = fixture.diverge();
    let error = git_engine::pull_branch_aborting_conflicts_with_checkpoint(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::Merge },
        &Credentials::default(),
        &|| false,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    let Error::PullConflict { paths } = error else {
        panic!("expected pull conflict: {error:?}");
    };
    assert_eq!(paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(fixture.local.state(), git2::RepositoryState::Clean);
    assert_eq!(fixture.local.head().unwrap().peel_to_commit().unwrap().id(), local);
}

#[test]
fn configured_merge_policy_merges_diverged_branches_like_git() {
    const LOCAL_FILE: &str = "local-only.txt";
    const LOCAL_CONTENT: &str = "local change\n";
    const LOCAL_MESSAGE: &str = "local change";
    let fixture = BareRemoteFixture::new("pull-configured-merge");
    let stock_path = fixture.root().join("stock-pull-merge");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    for repository in [&fixture.local, &stock] {
        let mut config = repository.config().unwrap();
        config.set_bool("pull.rebase", false).unwrap();
        test_support::configure_identity(repository, COMMITTER_NAME, COMMITTER_EMAIL);
        let parent = repository.head().unwrap().target().unwrap();
        test_support::write_and_stage(repository, LOCAL_FILE, LOCAL_CONTENT);
        commit_all(repository, LOCAL_MESSAGE, Some(parent));
    }
    let advanced = fixture.advance_remote();
    let stock_output = test_support::git_command(&stock_path).arg("pull").output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let policy = git_engine::configured_pull_policy(
        path(&fixture),
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
    .unwrap();
    let outcome = pull(&fixture, policy);
    assert_eq!(outcome.status, PullStatus::Merged);
    let head = fixture.local.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_count(), 2);
    assert_eq!(head.parent_id(1).unwrap(), advanced);
    assert_eq!(
        head.tree().unwrap().id(),
        stock.head().unwrap().peel_to_commit().unwrap().tree().unwrap().id()
    );
}

#[test]
fn pull_up_to_date_then_fast_forward_reports_exact_refs_and_oids() {
    let fixture = BareRemoteFixture::new("pull-fast-forward");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::UpToDate);
    let target = fixture.advance_remote();
    let outcome = pull(&fixture, PullPolicy::FastForwardOnly);
    assert_eq!(outcome.status, PullStatus::FastForwarded);
    assert_eq!(outcome.branch_name.as_deref(), Some("main"));
    assert_eq!(outcome.remote_name.as_deref(), Some("origin"));
    assert_eq!(outcome.upstream_ref.as_deref(), Some("refs/remotes/origin/main"));
    assert_eq!(outcome.previous_oid, Some(before.to_string()));
    assert_eq!(outcome.target_oid, Some(target.to_string()));
    assert_eq!(outcome.head_oid, Some(target.to_string()));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        REMOTE_CONTENT
    );
}

#[test]
fn fast_forward_preserves_unrelated_local_edits_like_git() {
    const LOCAL_FILE: &str = "local-edit.txt";
    const BASE_CONTENT: &str = "base\n";
    const EDITED_CONTENT: &str = "edited\n";
    const FILE_MODE: i32 = 0o100644;
    for staged in [false, true] {
        let fixture = BareRemoteFixture::new("pull-unrelated-edits");
        let parent = fixture.remote.head().unwrap().peel_to_commit().unwrap();
        let base_tree = parent.tree().unwrap();
        let blob = fixture.remote.blob(BASE_CONTENT.as_bytes()).unwrap();
        let mut builder = fixture.remote.treebuilder(Some(&base_tree)).unwrap();
        builder.insert(LOCAL_FILE, blob, FILE_MODE).unwrap();
        let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
        let signature = git2::Signature::now(COMMITTER_NAME, COMMITTER_EMAIL).unwrap();
        fixture
            .remote
            .commit(Some(MAIN_REF), &signature, &signature, "add local file", &tree, &[&parent])
            .unwrap();
        assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
        let stock_path = fixture.root().join("stock-pull-unrelated-edits");
        let stock =
            git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
        for repository in [&fixture.local, &stock] {
            write_file(repository.workdir().unwrap(), LOCAL_FILE, EDITED_CONTENT);
            if staged {
                let mut index = repository.index().unwrap();
                index.read(true).unwrap();
                index.add_path(Path::new(LOCAL_FILE)).unwrap();
                index.write().unwrap();
            }
        }
        let target = fixture.advance_remote();
        let stock_output =
            test_support::git_command(&stock_path).arg("pull").arg("--ff-only").output().unwrap();
        assert!(stock_output.status.success(), "{stock_output:?}");
        let outcome = pull(&fixture, PullPolicy::FastForwardOnly);
        assert_eq!(outcome.status, PullStatus::FastForwarded);
        assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
        assert_eq!(fixture.local.head().unwrap().target(), stock.head().unwrap().target());
        for repository in [&fixture.local, &stock] {
            assert_eq!(
                std::fs::read_to_string(repository.workdir().unwrap().join(LOCAL_FILE)).unwrap(),
                EDITED_CONTENT
            );
            let mut index = repository.index().unwrap();
            index.read(true).unwrap();
            let indexed = index.get_path(Path::new(LOCAL_FILE), 0).unwrap();
            assert_eq!(
                repository.find_blob(indexed.id).unwrap().content(),
                if staged { EDITED_CONTENT.as_bytes() } else { BASE_CONTENT.as_bytes() }
            );
        }
    }
}

#[test]
fn dirty_fast_forward_refuses_a_branch_switch_after_preflight() {
    const LOCAL_FILE: &str = "local-edit.txt";
    let fixture = BareRemoteFixture::new("pull-dirty-head-switch");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    fixture.local.branch("other", &fixture.local.find_commit(before).unwrap(), false).unwrap();
    let target = fixture.advance_remote();
    write_file(fixture.local.workdir().unwrap(), LOCAL_FILE, "local edit\n");
    let seen_target = std::cell::Cell::new(false);
    let switched = std::cell::Cell::new(false);
    let outcome = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| {
            if fixture.local.refname_to_id(TRACKING_REF).unwrap() == target
                && seen_target.replace(true)
                && !switched.replace(true)
            {
                fixture.local.set_head("refs/heads/other").unwrap();
            }
            false
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(switched.get());
    assert_eq!(outcome.refusal_reason, Some(PullRefusalReason::HeadChanged));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(fixture.local.refname_to_id("refs/heads/other").unwrap(), before);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(LOCAL_FILE)).unwrap(),
        "local edit\n"
    );
}

#[test]
fn divergent_pull_requires_explicit_rebase_and_retains_native_conflict_recovery() {
    let fixture = BareRemoteFixture::new("pull-diverged");
    let (before, target) = fixture.diverge();
    let refused = pull(&fixture, PullPolicy::FastForwardOnly);
    assert_eq!(refused.refusal_reason, Some(PullRefusalReason::Diverged));
    assert_eq!(refused.target_oid, Some(target.to_string()));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    let paused = pull(&fixture, PullPolicy::Rebase);
    assert_eq!(paused.status, PullStatus::Paused);
    assert!(paused.rebase.unwrap().pause.is_none());
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(fixture.local.state(), git2::RepositoryState::RebaseInteractive);
    let conflicts = git_engine::get_merge_conflicts(path(&fixture)).unwrap();
    assert!(!conflicts.is_empty(), "actual conflict population");
    git_engine::abort_native_rebase(
        path(&fixture),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
}

#[test]
fn gui_pull_conflict_restores_original_checkout() {
    let fixture = BareRemoteFixture::new("pull-gui-conflict");
    let (before, _) = fixture.diverge();
    let original = std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap();

    let result = git_engine::pull_branch_aborting_conflicts_with_checkpoint(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::Rebase },
        &Credentials::default(),
        &|| false,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );

    assert!(matches!(result, Err(Error::RebaseConflict { .. })), "{result:?}");
    assert_eq!(fixture.local.state(), git2::RepositoryState::Clean);
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        original
    );
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    assert!(!index.is_empty());
    assert!(!index.has_conflicts());
}

#[test]
fn divergent_rebase_reapplies_disjoint_edit_to_remote_changed_file_like_git() {
    const BASE_CONTENT: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";
    const LOCAL_CONTENT: &str = "local\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";
    const REMOTE_CONTENT: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nremote\n";
    const MERGED_CONTENT: &str = "local\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nremote\n";
    const LOCAL_FILE: &str = "local.txt";
    const FILE_MODE: i32 = 0o100644;
    let fixture = BareRemoteFixture::new("pull-rebase-disjoint-same-file");
    let parent = fixture.remote.head().unwrap().peel_to_commit().unwrap();
    let blob = fixture.remote.blob(BASE_CONTENT.as_bytes()).unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.insert(TRACKED_FILE, blob, FILE_MODE).unwrap();
    let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
    let signature = common::test_signature();
    fixture
        .remote
        .commit(Some(MAIN_REF), &signature, &signature, "multiline base", &tree, &[&parent])
        .unwrap();
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
    let stock_path = fixture.root().join("stock-pull-rebase-disjoint");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    for repository in [&fixture.local, &stock] {
        test_support::configure_identity(repository, COMMITTER_NAME, COMMITTER_EMAIL);
        let before = repository.head().unwrap().target().unwrap();
        write_file(repository.workdir().unwrap(), LOCAL_FILE, "committed local\n");
        let mut index = repository.index().unwrap();
        index.read(true).unwrap();
        index.add_path(Path::new(LOCAL_FILE)).unwrap();
        index.write().unwrap();
        drop(index);
        commit_all(repository, "local commit", Some(before));
        write_file(repository.workdir().unwrap(), TRACKED_FILE, LOCAL_CONTENT);
    }
    let parent = fixture.remote.head().unwrap().peel_to_commit().unwrap();
    let blob = fixture.remote.blob(REMOTE_CONTENT.as_bytes()).unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.insert(TRACKED_FILE, blob, FILE_MODE).unwrap();
    let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
    let target = fixture
        .remote
        .commit(Some(MAIN_REF), &signature, &signature, "remote edit", &tree, &[&parent])
        .unwrap();

    let stock_output = test_support::git_command(&stock_path)
        .args(["pull", "--rebase", "--autostash"])
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let outcome = pull(&fixture, PullPolicy::Rebase);

    assert_eq!(outcome.status, PullStatus::Rebased);
    let head = fixture.local.head().unwrap().peel_to_commit().unwrap();
    let stock_head = stock.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_id(0).unwrap(), target);
    assert_eq!(head.tree_id(), stock_head.tree_id());
    for repository in [&fixture.local, &stock] {
        assert_eq!(
            std::fs::read_to_string(repository.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
            MERGED_CONTENT
        );
        let mut index = repository.index().unwrap();
        index.read(true).unwrap();
        let indexed = index.get_path(Path::new(TRACKED_FILE), 0).unwrap();
        assert_eq!(repository.find_blob(indexed.id).unwrap().content(), REMOTE_CONTENT.as_bytes());
    }
}

#[test]
fn divergent_rebase_preserves_staged_and_unstaged_versions() {
    const STAGED_FILE: &str = "staged.txt";
    const STAGED_CONTENT: &str = "staged edit\n";
    const WORKTREE_CONTENT: &str = "unstaged edit\n";
    const LOCAL_FILE: &str = "local.txt";
    const LOCAL_CONTENT: &str = "local commit\n";
    let fixture = BareRemoteFixture::new("pull-rebase-staged-edit");
    test_support::configure_identity(&fixture.local, COMMITTER_NAME, COMMITTER_EMAIL);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    write_file(fixture.local.workdir().unwrap(), LOCAL_FILE, LOCAL_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(LOCAL_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, "local", Some(before));
    write_file(fixture.local.workdir().unwrap(), STAGED_FILE, STAGED_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(STAGED_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    write_file(fixture.local.workdir().unwrap(), STAGED_FILE, WORKTREE_CONTENT);
    let target = fixture.advance_remote();

    let outcome = pull(&fixture, PullPolicy::Rebase);

    assert_eq!(outcome.status, PullStatus::Rebased);
    assert_eq!(
        fixture.local.head().unwrap().peel_to_commit().unwrap().parent_id(0).unwrap(),
        target
    );
    let index = fixture.local.index().unwrap();
    let staged = index.get_path(Path::new(STAGED_FILE), 0).unwrap();
    assert_eq!(fixture.local.find_blob(staged.id).unwrap().content(), STAGED_CONTENT.as_bytes());
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(STAGED_FILE)).unwrap(),
        WORKTREE_CONTENT
    );
}

#[test]
fn pull_refuses_dirty_detached_missing_upstream_and_active_operation_without_mutation() {
    let fixture = BareRemoteFixture::new("pull-refusals");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let stock_path = fixture.root().join("stock-pull-conflict");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    fixture.advance_remote();
    fixture.dirty_worktree();
    write_file(stock.workdir().unwrap(), TRACKED_FILE, common::bare_remote::DIRTY_CONTENT);
    let stock_output =
        test_support::git_command(&stock_path).arg("pull").arg("--ff-only").output().unwrap();
    assert!(!stock_output.status.success(), "{stock_output:?}");
    let bytes = std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap();
    assert_eq!(
        pull(&fixture, PullPolicy::Rebase).refusal_reason,
        Some(PullRefusalReason::DirtyWorktree)
    );
    assert_eq!(std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(), bytes);
    assert_eq!(
        fixture.local.refname_to_id(MAIN_REF).unwrap(),
        stock.refname_to_id(MAIN_REF).unwrap()
    );
    fixture.local.set_head_detached(before).unwrap();
    assert_eq!(
        pull(&fixture, PullPolicy::FastForwardOnly).refusal_reason,
        Some(PullRefusalReason::DetachedHead)
    );
    fixture.local.set_head(MAIN_REF).unwrap();
    std::fs::write(fixture.local.path().join("MERGE_HEAD"), before.to_string()).unwrap();
    assert_eq!(
        pull(&fixture, PullPolicy::Rebase).refusal_reason,
        Some(PullRefusalReason::OperationInProgress)
    );
    std::fs::remove_file(fixture.local.path().join("MERGE_HEAD")).unwrap();
    fixture.local.find_branch("main", git2::BranchType::Local).unwrap().set_upstream(None).unwrap();
    assert_eq!(
        pull(&fixture, PullPolicy::FastForwardOnly).refusal_reason,
        Some(PullRefusalReason::MissingUpstream)
    );
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
}

#[test]
fn cancellation_before_and_after_fetch_never_moves_head() {
    let fixture = BareRemoteFixture::new("pull-cancelled");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let target = fixture.advance_remote();
    let source = Credentials::default();
    let request = PullRequest { target: None, expected_branch: None, policy: PullPolicy::Rebase };
    let cancelled = git_engine::pull_branch(
        path(&fixture),
        &request,
        &source,
        &|| true,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(cancelled.status, PullStatus::Cancelled);
    let checks = AtomicUsize::new(0);
    let outcome = git_engine::pull_branch(
        path(&fixture),
        &request,
        &source,
        &|| {
            checks.fetch_add(1, Ordering::SeqCst);
            fixture.local.refname_to_id("refs/remotes/origin/main").unwrap() == target
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(outcome.status, PullStatus::Cancelled);
    assert!(checks.load(Ordering::SeqCst) >= 2);
    assert_eq!(fixture.local.refname_to_id("refs/remotes/origin/main").unwrap(), target);
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(source.0.load(Ordering::SeqCst), 0);
}

#[test]
fn fast_forward_refuses_to_overwrite_a_colliding_ignored_file() {
    let fixture = BareRemoteFixture::new("pull-ignored-collision");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let original_tree = fixture.local.find_commit(before).unwrap().tree_id();
    let ignored = fixture.local.workdir().unwrap().join("build-cache.bin");
    std::fs::write(fixture.local.path().join("info/exclude"), "build-cache.bin\n").unwrap();
    std::fs::write(&ignored, b"local ignored bytes").unwrap();
    assert!(fixture.local.is_path_ignored(Path::new("build-cache.bin")).unwrap());
    let parent = fixture.remote.find_commit(before).unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    let blob = fixture.remote.blob(b"incoming tracked bytes").unwrap();
    builder.insert("build-cache.bin", blob, 0o100644).unwrap();
    let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
    let signature = common::test_signature();
    let target = fixture
        .remote
        .commit(Some(MAIN_REF), &signature, &signature, "add ignored path", &tree, &[&parent])
        .unwrap();
    let error = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Rebase { .. }));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(fixture.local.index().unwrap().write_tree().unwrap(), original_tree);
    assert_eq!(std::fs::read(&ignored).unwrap(), b"local ignored bytes");
    let listing = git_engine::list_rebase_recoveries(path(&fixture)).unwrap();
    assert!(listing.entries.is_empty(), "safe refusal must discard its sequencer");
    std::fs::remove_file(&ignored).unwrap();
    let completed = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let target_oid = target.to_string();
    assert_eq!(completed.target_oid.as_deref(), Some(target_oid.as_str()));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
    assert_eq!(std::fs::read(&ignored).unwrap(), b"incoming tracked bytes");
}

const FILTERED_FILE: &str = "filtered.txt";
const LOCAL_ONLY_FILE: &str = "local-only.md";

fn smudged_remote_commit(fixture: &BareRemoteFixture) -> git2::Oid {
    let mut config = fixture.local.config().unwrap();
    config.set_str("filter.upper.smudge", "tr '[:lower:]' '[:upper:]'").unwrap();
    config.set_str("filter.upper.clean", "tr '[:upper:]' '[:lower:]'").unwrap();
    let parent = fixture.remote.find_reference(MAIN_REF).unwrap().peel_to_commit().unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    let attributes = fixture.remote.blob(b"*.txt filter=upper\n").unwrap();
    builder.insert(".gitattributes", attributes, 0o100644).unwrap();
    let blob = fixture.remote.blob(b"incoming\n").unwrap();
    builder.insert(FILTERED_FILE, blob, 0o100644).unwrap();
    let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
    let signature = common::test_signature();
    fixture
        .remote
        .commit(Some(MAIN_REF), &signature, &signature, "filtered", &tree, &[&parent])
        .unwrap()
}

#[test]
fn fast_forward_runs_the_configured_smudge_filter() {
    let fixture = BareRemoteFixture::new("pull-filtered-fast-forward");
    let target = smudged_remote_commit(&fixture);
    let outcome = pull(&fixture, PullPolicy::FastForwardOnly);
    assert_eq!(outcome.status, PullStatus::FastForwarded);
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
    let path = fixture.local.workdir().unwrap().join(FILTERED_FILE);
    assert_eq!(std::fs::read(path).unwrap(), b"INCOMING\n");
}

#[test]
fn rebase_pull_runs_the_configured_smudge_filter() {
    let fixture = BareRemoteFixture::new("pull-filtered-rebase");
    test_support::configure_identity(&fixture.local, COMMITTER_NAME, COMMITTER_EMAIL);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    write_file(&workdir, LOCAL_ONLY_FILE, "local\n");
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(LOCAL_ONLY_FILE)).unwrap();
    index.write().unwrap();
    commit_all(&fixture.local, "local only", Some(before));
    smudged_remote_commit(&fixture);
    let outcome = pull(&fixture, PullPolicy::Rebase);
    assert_eq!(outcome.status, PullStatus::Rebased);
    assert_eq!(std::fs::read(workdir.join(FILTERED_FILE)).unwrap(), b"INCOMING\n");
}

#[test]
fn a_failing_smudge_filter_leaves_the_pull_target_untouched() {
    let fixture = BareRemoteFixture::new("pull-filter-failure");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let target = smudged_remote_commit(&fixture);
    let mut config = fixture.local.config().unwrap();
    config.set_str("filter.upper.smudge", "false").unwrap();
    config.set_str("filter.upper.required", "true").unwrap();
    git_engine::pull_branch(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert!(!workdir.join(".gitattributes").exists());
    assert!(!workdir.join(FILTERED_FILE).exists());
    config.set_str("filter.upper.smudge", "tr '[:lower:]' '[:upper:]'").unwrap();
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
}

#[test]
fn pull_refuses_another_checked_out_branch_before_fetching() {
    let fixture = BareRemoteFixture::new("pull-wrong-branch");
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let tracking = fixture.local.refname_to_id(TRACKING_REF).unwrap();
    let advanced = fixture.advance_remote();
    assert_ne!(advanced, tracking);
    let other = "refs/heads/other";
    fixture.local.reference(other, base, true, "fixture").unwrap();
    fixture.local.set_head(other).unwrap();
    let mut config = fixture.local.config().unwrap();
    config.set_bool("branch.main.rebase", true).unwrap();
    config.set_bool("branch.other.rebase", false).unwrap();
    assert_eq!(
        git_engine::configured_pull_policy(
            path(&fixture),
            Some("main"),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        Some(PullPolicy::Rebase)
    );
    let outcome = git_engine::pull_branch(
        path(&fixture),
        &PullRequest {
            target: None,
            policy: PullPolicy::Rebase,
            expected_branch: Some("main".into()),
        },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(outcome.status, PullStatus::Refused);
    assert_eq!(outcome.refusal_reason, Some(PullRefusalReason::HeadChanged));
    assert_eq!(fixture.local.head().unwrap().name().unwrap(), other);
    assert_eq!(fixture.local.refname_to_id(other).unwrap(), base);
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), base);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), tracking);
}

#[test]
fn rejected_push_pull_integrates_origin_feature_instead_of_configured_origin_main() {
    for policy in [PullPolicy::Merge, PullPolicy::Rebase] {
        let fixture = BareRemoteFixture::new("pull-rejected-feature");
        test_support::configure_identity(&fixture.local, COMMITTER_NAME, COMMITTER_EMAIL);
        let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
        let main = fixture.advance_remote();
        let feature_ref = "refs/heads/feature";
        let feature = commit_child_tree(
            &fixture.remote,
            Some(feature_ref),
            base,
            &[("feature.txt", "feature change")],
            "remote feature",
            &common::test_signature(),
        );
        fixture.local.reference(feature_ref, base, true, "fixture").unwrap();
        fixture.local.set_head(feature_ref).unwrap();
        fixture
            .local
            .find_branch("feature", git2::BranchType::Local)
            .unwrap()
            .set_upstream(Some("origin/main"))
            .unwrap();
        assert_eq!(
            fixture
                .local
                .find_branch("feature", git2::BranchType::Local)
                .unwrap()
                .upstream()
                .unwrap()
                .get()
                .name()
                .unwrap(),
            TRACKING_REF
        );
        fixture
            .local
            .config()
            .unwrap()
            .set_bool("branch.feature.rebase", policy == PullPolicy::Rebase)
            .unwrap();
        write_file(fixture.local.workdir().unwrap(), "local.txt", "local feature");
        test_support::stage(&fixture.local, "local.txt");
        let local = commit_all(&fixture.local, "local feature", Some(base));
        let mut request = PullRequest {
            expected_branch: Some("feature".into()),
            policy: if policy == PullPolicy::Merge {
                PullPolicy::Rebase
            } else {
                PullPolicy::Merge
            },
            target: Some(shared_types::PullTarget {
                remote_name: "origin".into(),
                branch_name: "feature".into(),
                expected_oid: base.to_string(),
            }),
        };
        let run = |request: &PullRequest| {
            git_engine::pull_branch(
                path(&fixture),
                request,
                &Credentials::default(),
                &|| false,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                git_engine::StructuralPolicy::Enabled,
            )
        };
        assert_eq!(run(&request).unwrap().refusal_reason, Some(PullRefusalReason::RemoteChanged));
        assert_eq!(fixture.local.refname_to_id(feature_ref).unwrap(), local);
        request.target.as_mut().unwrap().expected_oid = feature.to_string();
        let outcome = run(&request).unwrap();
        assert_eq!(outcome.upstream_ref.as_deref(), Some("refs/remotes/origin/feature"));
        assert_eq!(outcome.target_oid, Some(feature.to_string()));
        assert_eq!(
            outcome.status,
            if policy == PullPolicy::Merge { PullStatus::Merged } else { PullStatus::Rebased }
        );
        let head = fixture.local.refname_to_id(feature_ref).unwrap();
        assert!(fixture.local.graph_descendant_of(head, feature).unwrap());
        assert_ne!(outcome.head_oid, Some(main.to_string()));
        assert_eq!(
            std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
            common::bare_remote::INITIAL_CONTENT
        );
        assert!(fixture.local.workdir().unwrap().join("local.txt").exists());
        assert!(fixture.local.workdir().unwrap().join("feature.txt").exists());
        assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), base);
        assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), base);
    }
}

fn commit_and_stage(fixture: &BareRemoteFixture, name: &str, content: &str) {
    write_file(fixture.local.workdir().unwrap(), name, content);
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    index.add_path(Path::new(name)).unwrap();
    index.write().unwrap();
}

#[test]
fn an_edit_that_does_not_fit_after_the_rebase_is_reported_and_kept_in_the_stash() {
    let fixture = BareRemoteFixture::new("pull-autostash-conflict");
    test_support::configure_identity(&fixture.local, COMMITTER_NAME, COMMITTER_EMAIL);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    commit_and_stage(&fixture, "local.txt", "local commit\n");
    commit_all(&fixture.local, "local", Some(before));
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, "an edit of mine\n");
    let target = fixture.advance_remote();

    let request = PullRequest { target: None, expected_branch: None, policy: PullPolicy::Rebase };
    let state = tracked_state(&fixture, TRACKED_FILE);
    let asked = git_engine::pull_branch_with_checkpoint(
        path(&fixture),
        &request,
        &Credentials::default(),
        &|| false,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(
        matches!(&asked, Err(Error::SwitchMutationRefused { context, .. })
            if context.pull_rebase == Some(true)),
        "{asked:?}"
    );
    assert_eq!(tracked_state(&fixture, TRACKED_FILE), state);
    assert!(git_engine::list_stashes(path(&fixture)).unwrap().entries.is_empty());

    let file = fixture.local.workdir().unwrap().join(TRACKED_FILE);
    let edit = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let deleted = git_engine::pull_branch_with_checkpoint(
        path(&fixture),
        &request,
        &Credentials::default(),
        &|| false,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(matches!(deleted, Err(Error::SwitchMutationRefused { .. })), "{deleted:?}");
    std::fs::write(&file, edit).unwrap();

    let result = git_engine::pull_branch(
        path(&fixture),
        &request,
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );

    assert!(
        matches!(
            result,
            Err(Error::RebasedLocalChanges { left: RebasedLeft::ConflictsKeptInStash })
        ),
        "{result:?}"
    );
    let head = fixture.local.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_id(0).unwrap(), target);
    assert_eq!(git_engine::list_stashes(path(&fixture)).unwrap().entries.len(), 1);
}

fn phone_pull(
    fixture: &BareRemoteFixture,
    policy: PullPolicy,
) -> Result<shared_types::PullOutcome> {
    git_engine::pull_branch_aborting_conflicts_with_checkpoint(
        path(fixture),
        &PullRequest { target: None, expected_branch: None, policy },
        &Credentials::default(),
        &|| false,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
}

fn tracked_state(fixture: &BareRemoteFixture, name: &str) -> (git2::Oid, git2::Oid, String) {
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    let file = fixture.local.workdir().unwrap().join(name);
    (
        fixture.local.refname_to_id(MAIN_REF).unwrap(),
        index.write_tree().unwrap(),
        std::fs::read_to_string(file).unwrap(),
    )
}

#[test]
fn a_phone_pull_that_must_merge_or_rebase_is_refused_over_staged_work() {
    const STAGED_FILE: &str = "staged.txt";
    let fixture = BareRemoteFixture::new("pull-phone-staged");
    fixture.diverge();
    commit_and_stage(&fixture, STAGED_FILE, "staged\n");
    let before = tracked_state(&fixture, STAGED_FILE);

    for policy in [PullPolicy::Merge, PullPolicy::Rebase] {
        let outcome = phone_pull(&fixture, policy).unwrap();
        assert_eq!(outcome.status, PullStatus::Refused);
        assert_eq!(outcome.refusal_reason, Some(PullRefusalReason::DirtyWorktree));
        assert_eq!(fixture.local.state(), git2::RepositoryState::Clean);
        assert_eq!(tracked_state(&fixture, STAGED_FILE), before);
    }
}

#[test]
fn a_merge_ended_by_its_time_limit_is_left_as_it_is() {
    let fixture = BareRemoteFixture::new("pull-phone-timeout");
    test_support::configure_identity(&fixture.local, COMMITTER_NAME, COMMITTER_EMAIL);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    commit_and_stage(&fixture, "local.txt", "local commit\n");
    commit_all(&fixture.local, "local", Some(base));
    fixture.advance_remote();
    let hook = fixture.local.path().join("hooks/pre-merge-commit");
    std::fs::write(&hook, "#!/bin/sh\nsleep 60\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let head = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let tracked = fixture.local.workdir().unwrap().join(TRACKED_FILE);
    let original = std::fs::read(&tracked).unwrap();

    let result = git_engine::with_process_limit(Some(Duration::from_secs(2)), || {
        phone_pull(&fixture, PullPolicy::Merge)
    });

    assert!(matches!(result, Err(Error::OperationTimedOut { .. })), "{result:?}");
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), head);
    assert_ne!(std::fs::read(&tracked).unwrap(), original);
    assert!(fixture.local.workdir().unwrap().join("local.txt").exists());
    assert!(!fixture.local.path().join("index.lock").exists());
}

#[test]
fn a_phone_pull_is_refused_over_an_edit_hidden_as_assume_unchanged() {
    let fixture = BareRemoteFixture::new("pull-phone-hidden");
    fixture.diverge();
    let status = Command::new("git")
        .current_dir(fixture.local.workdir().unwrap())
        .args(["update-index", "--assume-unchanged", TRACKED_FILE])
        .status()
        .unwrap();
    assert!(status.success());
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, "a hidden edit\n");
    let head = fixture.local.refname_to_id(MAIN_REF).unwrap();

    for policy in [PullPolicy::Merge, PullPolicy::Rebase] {
        let outcome = phone_pull(&fixture, policy).unwrap();
        assert_eq!(outcome.refusal_reason, Some(PullRefusalReason::DirtyWorktree));
        assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), head);
        let held = fixture.local.workdir().unwrap().join(TRACKED_FILE);
        assert_eq!(std::fs::read_to_string(held).unwrap(), "a hidden edit\n");
    }
}

#[test]
fn an_app_rebase_pull_asks_over_an_edit_hidden_as_assume_unchanged() {
    let fixture = BareRemoteFixture::new("pull-app-hidden");
    fixture.diverge();
    let status = Command::new("git")
        .current_dir(fixture.local.workdir().unwrap())
        .args(["update-index", "--assume-unchanged", TRACKED_FILE])
        .status()
        .unwrap();
    assert!(status.success());
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, "a hidden edit\n");
    let error = git_engine::pull_branch_with_checkpoint(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::Rebase },
        &Credentials::default(),
        &|| false,
        &|_| Ok(()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::SwitchMutationRefused { .. }), "{error:?}");
    let held = fixture.local.workdir().unwrap().join(TRACKED_FILE);
    assert_eq!(std::fs::read_to_string(held).unwrap(), "a hidden edit\n");
}

#[test]
fn a_blocked_pull_merge_fetches_before_stashing_and_reports_the_kept_stash() {
    let fixture = BareRemoteFixture::new("pull-rebase-choice");
    test_support::configure_identity(&fixture.local, COMMITTER_NAME, COMMITTER_EMAIL);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    commit_and_stage(&fixture, "local.txt", "local commit\n");
    commit_all(&fixture.local, "local commit", Some(before));
    fixture.dirty_worktree();
    let target = fixture.advance_remote();
    let request = PullRequest { target: None, expected_branch: None, policy: PullPolicy::Merge };
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let policy = git_engine::StructuralPolicy::Disabled;
    let error = git_engine::pull_branch_with_checkpoint(
        path(&fixture),
        &request,
        &Credentials::default(),
        &|| false,
        &|_| Ok(()),
        environment,
        policy,
    )
    .unwrap_err();
    let Error::SwitchMutationRefused {
        context,
        reason: shared_errors::SwitchMutationRefusal::FilesInTheWay { tracked, .. },
        ..
    } = error
    else {
        panic!("expected local changes dialog");
    };
    assert_eq!(tracked, [TRACKED_FILE.to_owned()]);
    assert_eq!(context.target, target.to_string());
    let changes = shared_types::SwitchWithChangesRequest {
        target: context.target,
        choice: shared_types::SwitchChangesChoice::StashAndSwitch,
        include_untracked: false,
        expected_head_oid: context.head_oid,
        expected_branch: context.head_branch,
    };
    let pulled = git_engine::pull_branch_with_changes(
        path(&fixture),
        (&request, &changes),
        &Credentials::default(),
        &|| false,
        &|_| {
            assert_eq!(
                std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE))
                    .unwrap(),
                common::bare_remote::DIRTY_CONTENT
            );
            Ok(())
        },
        environment,
        policy,
    )
    .unwrap();
    assert_eq!(pulled.status, PullStatus::Merged);
    assert_eq!(
        pulled.local_changes.as_ref().unwrap().status,
        shared_types::SwitchReturnStatus::Kept
    );
    let head = fixture.local.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_id(1).unwrap(), target);
    assert_eq!(pulled.head_oid, Some(head.id().to_string()));
    assert_eq!(git_engine::list_stashes(path(&fixture)).unwrap().entries.len(), 1);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        REMOTE_CONTENT
    );
}

#[test]
fn a_branch_with_two_upstream_branches_is_not_pulled() {
    let fixture = BareRemoteFixture::new("pull-two-upstreams");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    fixture.local.config().unwrap().set_multivar(LOCAL_MERGE_KEY, "^$", "refs/heads/side").unwrap();
    fixture.advance_remote();

    let error = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { target: None, expected_branch: None, policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();

    assert!(
        matches!(&error, Error::Validation { reason } if reason.contains("multiple upstream")),
        "{error:?}"
    );
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
}

#[test]
fn an_only_smudged_lfs_file_is_not_a_local_change() {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    common::lfs_smudged::commit_smudged(&repository, "data.bin");
    let root = directory.path().to_str().unwrap();
    assert!(!git_engine::has_tracked_changes(root).unwrap());
    assert_eq!(git_engine::disposable_worktree_folders(root).unwrap(), Some(Vec::new()));
}

#[test]
fn a_failing_required_filter_counts_the_file_as_edited() {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    common::lfs_smudged::commit_smudged(&repository, "data.bin");
    let mut config = repository.config().unwrap();
    config.set_str("filter.lfs.clean", "false").unwrap();
    assert!(git_engine::has_tracked_changes(directory.path().to_str().unwrap()).unwrap());
}

#[test]
fn a_sparse_checkout_fast_forwards_a_change_outside_the_cone() {
    let fixture = BareRemoteFixture::new("pull-sparse-outside");
    let root = fixture.local.workdir().unwrap().to_path_buf();
    fixture.local.config().unwrap().set_bool("core.sparseCheckout", true).unwrap();
    let patterns = fixture.local.path().join("info/sparse-checkout");
    std::fs::create_dir_all(patterns.parent().unwrap()).unwrap();
    std::fs::write(patterns, format!("/*\n!/{TRACKED_FILE}\n")).unwrap();
    test_support::git(&root, &["update-index", "--skip-worktree", TRACKED_FILE]);
    std::fs::remove_file(root.join(TRACKED_FILE)).unwrap();
    let target = fixture.advance_remote();

    let outcome = pull(&fixture, PullPolicy::FastForwardOnly);

    assert_eq!(outcome.status, PullStatus::FastForwarded);
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
    assert!(!root.join(TRACKED_FILE).exists());
}
