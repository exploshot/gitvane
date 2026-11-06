use crate::common;

use common::{
    bare_remote::{BareRemoteFixture, MAIN_REF, REMOTE_CONTENT, TRACKED_FILE, TRACKING_REF},
    commit_all, write_file,
};
use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use shared_errors::{Error, Result};
use shared_types::{PullPolicy, PullRefusalReason, PullRequest, PullStatus};
use std::{
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

const USER_NAME_KEY: &str = "user.name";
const USER_EMAIL_KEY: &str = "user.email";
const COMMITTER_NAME: &str = "Pull fixture";
const COMMITTER_EMAIL: &str = "pull@example.test";
const CALLER_PULL_REBASE_CASE: &str = "GITVANE_CALLER_PULL_REBASE_CASE";
const CALLER_PULL_UPSTREAM_CASE: &str = "GITVANE_CALLER_PULL_UPSTREAM_CASE";
const CALLER_PULL_REMOTE_CONFIG: &str = "branch.main.remote";
const PULL_CONFIG_OUTPUT_LIMIT_BYTES: usize = 64 * 1024;
const FAST_FORWARD_REFLOG: &str = "pull: Fast-forward";
const PULL_REBASE_FINISH_REFLOG_PREFIX: &str = "pull --rebase (finish)";
const START_MARKER_SUBJECT: &str = "note (start) marker";
const HEAD_REFERENCE: &str = "HEAD";
const START_MARKER_FILE: &str = "start-marker.txt";
const RESOLVED_CONTENT: &str = "resolved conflict\n";
const TICKET_ID_MARKER: &str = "NGG-";
const UNTRACKED_FILE: &str = "untracked-note.txt";
const UNTRACKED_CONTENT: &str = "untracked\n";

#[test]
fn caller_pull_upstream_and_refspec_match_stock_git() {
    const TEST: &str = "caller_pull_upstream_and_refspec_match_stock_git";
    const SIDE_REF: &str = "refs/heads/side";
    const SIDE_TRACKING: &str = "refs/remotes/caller/side";
    const SIDE_REFSPEC: &str = "+refs/heads/side:refs/remotes/caller/side";
    if std::env::var_os(CALLER_PULL_UPSTREAM_CASE).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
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
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let fixture = BareRemoteFixture::new("caller-pull-upstream");
    unsafe { std::env::set_var("GIT_CONFIG_VALUE_2", fixture.remote.path()) };
    let stock_path = fixture.root().join("stock-pull-upstream");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let advanced = fixture.advance_remote();
    fixture.remote.reference(SIDE_REF, advanced, true, "fixture").unwrap();
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock_path)
        .args(["pull", "--ff-only"])
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let outcome = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { policy: PullPolicy::FastForwardOnly },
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
    const TEST: &str = "caller_pull_rebase_merges_selects_rebase_like_git";
    if std::env::var_os(CALLER_PULL_REBASE_CASE).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(CALLER_PULL_REBASE_CASE, "1")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "pull.rebase")
            .env("GIT_CONFIG_VALUE_0", "merges")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    let fixture = BareRemoteFixture::new("caller-pull-rebase-merges");
    let stock = Command::new("git")
        .arg("-C")
        .arg(path(&fixture))
        .args(["config", "--get", "pull.rebase"])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{stock:?}");
    assert_eq!(stock.stdout, b"merges\n");
    assert_eq!(
        git_engine::configured_pull_policy(
            path(&fixture),
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )
        .unwrap(),
        Some(PullPolicy::Rebase)
    );
}

#[derive(Default)]
struct Credentials(AtomicUsize);
impl CredentialSource for Credentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::MissingCredential { host: request.remote().host().into(), username: None })
    }
}
fn configure_committer(repository: &git2::Repository) {
    let mut config = repository.config().unwrap();
    config.set_str(USER_NAME_KEY, COMMITTER_NAME).unwrap();
    config.set_str(USER_EMAIL_KEY, COMMITTER_EMAIL).unwrap();
}
fn path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}
fn pull(fixture: &BareRemoteFixture, policy: PullPolicy) -> shared_types::PullOutcome {
    git_engine::pull_branch(
        path(fixture),
        &PullRequest { policy },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap()
}

#[test]
fn pull_prunes_deleted_tracking_refs_when_configured_like_git() {
    const SIDE_REF: &str = "refs/heads/side";
    const SIDE_TRACKING: &str = "refs/remotes/origin/side";
    const FETCH_PRUNE: &str = "fetch.prune";
    let fixture = BareRemoteFixture::new("pull-configured-prune");
    let stock_path = fixture.root().join("stock-pull-prune");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let main = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    fixture.remote.reference(SIDE_REF, main, true, "fixture").unwrap();
    for repository in [&fixture.local, &stock] {
        let output = Command::new("git")
            .arg("-C")
            .arg(repository.workdir().unwrap())
            .args(["fetch", "origin"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(repository.find_reference(SIDE_TRACKING).is_ok());
        repository.config().unwrap().set_bool(FETCH_PRUNE, true).unwrap();
    }
    fixture.remote.find_reference(SIDE_REF).unwrap().delete().unwrap();
    fixture.advance_remote();
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock_path)
        .args(["pull", "--ff-only"])
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
    assert!(stock.find_reference(SIDE_TRACKING).is_err());
    assert_eq!(
        fixture.local.find_reference(SIDE_TRACKING).is_err(),
        stock.find_reference(SIDE_TRACKING).is_err()
    );
}

#[test]
fn branch_rebase_setting_overrides_pull_rebase_setting() {
    let fixture = BareRemoteFixture::new("pull-branch-policy");
    let mut config = fixture.local.config().unwrap();
    config.set_bool("pull.rebase", true).unwrap();
    config.set_bool("branch.main.rebase", false).unwrap();
    assert_eq!(
        git_engine::configured_pull_policy(
            path(&fixture),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        Some(PullPolicy::Merge)
    );
    config.set_bool("pull.rebase", false).unwrap();
    config.set_bool("branch.main.rebase", true).unwrap();
    assert_eq!(
        git_engine::configured_pull_policy(
            path(&fixture),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        Some(PullPolicy::Rebase)
    );
}

#[test]
fn pull_rebase_false_selects_merge_even_without_a_global_pull_policy() {
    let fixture = BareRemoteFixture::new("pull-merge-policy");
    let mut config = fixture.local.config().unwrap();
    config.set_bool("pull.rebase", false).unwrap();
    assert_eq!(
        git_engine::configured_pull_policy(
            path(&fixture),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        Some(PullPolicy::Merge)
    );
}

#[test]
fn pull_follows_annotated_tags_according_to_remote_tag_option_like_git() {
    const TAG_REF: &str = "refs/tags/pull-release";
    const TAG_NAME: &str = "pull-release";
    const TAG_MESSAGE: &str = "release";
    const TAG_OPT: &str = "remote.origin.tagOpt";
    for (option, expected_tag) in [(None, true), (Some("--no-tags"), false), (Some("--tags"), true)]
    {
        let fixture = BareRemoteFixture::new("pull-tag-policy");
        let stock_path = fixture.root().join("stock-pull-tags");
        let stock =
            git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
        let advanced = fixture.advance_remote();
        let object = fixture.remote.find_object(advanced, None).unwrap();
        let signature = git2::Signature::now(COMMITTER_NAME, COMMITTER_EMAIL).unwrap();
        fixture.remote.tag(TAG_NAME, &object, &signature, TAG_MESSAGE, false).unwrap();
        for repository in [&fixture.local, &stock] {
            let mut config = repository.config().unwrap();
            config.set_bool("pull.rebase", false).unwrap();
            if let Some(option) = option {
                config.set_str(TAG_OPT, option).unwrap();
            }
        }
        let stock_output =
            Command::new("git").arg("-C").arg(&stock_path).arg("pull").output().unwrap();
        assert!(stock_output.status.success(), "{stock_output:?}");
        assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
        assert_eq!(fixture.local.refname_to_id(TAG_REF).is_ok(), expected_tag);
        assert_eq!(
            fixture.local.refname_to_id(TAG_REF).is_ok(),
            stock.refname_to_id(TAG_REF).is_ok()
        );
        assert_eq!(fixture.local.head().unwrap().target(), stock.head().unwrap().target());
    }
}

#[test]
fn pull_updates_other_configured_tracking_refs_like_git() {
    const SIDE_REF: &str = "refs/heads/side";
    const SIDE_TRACKING_REF: &str = "refs/remotes/origin/side";
    let fixture = BareRemoteFixture::new("pull-configured-refspecs");
    let stock_path = fixture.root().join("stock-pull-refspecs");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    stock.config().unwrap().set_bool("pull.rebase", false).unwrap();
    let advanced = fixture.advance_remote();
    fixture.remote.reference(SIDE_REF, advanced, true, "fixture").unwrap();
    let stock_output = Command::new("git").arg("-C").arg(&stock_path).arg("pull").output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
    assert_eq!(stock.refname_to_id(SIDE_TRACKING_REF).unwrap(), advanced);
    assert_eq!(fixture.local.refname_to_id(SIDE_TRACKING_REF).unwrap(), advanced);
    assert_eq!(fixture.local.head().unwrap().target(), stock.head().unwrap().target());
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
        configure_committer(repository);
        let parent = repository.head().unwrap().target().unwrap();
        write_file(repository.workdir().unwrap(), LOCAL_FILE, LOCAL_CONTENT);
        let mut index = repository.index().unwrap();
        index.add_path(Path::new(LOCAL_FILE)).unwrap();
        index.write().unwrap();
        commit_all(repository, LOCAL_MESSAGE, Some(parent));
    }
    let advanced = fixture.advance_remote();
    let stock_output = Command::new("git").arg("-C").arg(&stock_path).arg("pull").output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let policy = git_engine::configured_pull_policy(
        path(&fixture),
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
        let stock_output = Command::new("git")
            .arg("-C")
            .arg(&stock_path)
            .arg("pull")
            .arg("--ff-only")
            .output()
            .unwrap();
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
fn dirty_fast_forward_uses_the_checked_commit_when_tracking_advances() {
    const LOCAL_FILE: &str = "local-edit.txt";
    const LOCAL_CONTENT: &str = "local edit\n";
    const LATER_CONTENT: &str = "later remote change\n";
    const FILE_MODE: i32 = 0o100644;
    let fixture = BareRemoteFixture::new("pull-tracking-race");
    let target = fixture.advance_remote();
    write_file(fixture.local.workdir().unwrap(), LOCAL_FILE, LOCAL_CONTENT);
    let seen_target = std::cell::Cell::new(false);
    let later = std::cell::Cell::new(None);
    let outcome = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| {
            if fixture.local.refname_to_id(TRACKING_REF).unwrap() == target
                && seen_target.replace(true)
                && later.get().is_none()
            {
                let parent = fixture.local.find_commit(target).unwrap();
                let blob = fixture.local.blob(LATER_CONTENT.as_bytes()).unwrap();
                let mut builder = fixture.local.treebuilder(Some(&parent.tree().unwrap())).unwrap();
                builder.insert(TRACKED_FILE, blob, FILE_MODE).unwrap();
                let tree = fixture.local.find_tree(builder.write().unwrap()).unwrap();
                let signature = common::test_signature();
                let advanced = fixture
                    .local
                    .commit(None, &signature, &signature, "later", &tree, &[&parent])
                    .unwrap();
                fixture.local.reference(TRACKING_REF, advanced, true, "advance tracking").unwrap();
                later.set(Some(advanced));
            }
            false
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert!(later.get().is_some());
    assert_eq!(outcome.status, PullStatus::FastForwarded);
    assert_eq!(outcome.target_oid, Some(target.to_string()));
    assert_eq!(outcome.head_oid, Some(target.to_string()));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), later.get().unwrap());
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(LOCAL_FILE)).unwrap(),
        LOCAL_CONTENT
    );
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        REMOTE_CONTENT
    );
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
        &PullRequest { policy: PullPolicy::FastForwardOnly },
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
fn pull_ff_false_creates_a_merge_commit_for_a_fast_forwardable_upstream_like_git() {
    const PULL_FF_CONFIG: &str = "pull.ff";
    let fixture = BareRemoteFixture::new("pull-no-ff");
    let stock_path = fixture.root().join("stock-pull-no-ff");
    let stock =
        git2::Repository::clone(fixture.remote.path().to_str().unwrap(), &stock_path).unwrap();
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    assert_eq!(stock.refname_to_id(MAIN_REF).unwrap(), before);
    for repository in [&fixture.local, &stock] {
        repository.config().unwrap().set_bool(PULL_FF_CONFIG, false).unwrap();
        configure_committer(repository);
    }
    let target = fixture.advance_remote();
    let stock_output = Command::new("git").arg("-C").arg(&stock_path).arg("pull").output().unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    let policy = git_engine::configured_pull_policy(
        path(&fixture),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
    .unwrap();
    assert_eq!(policy, PullPolicy::Merge);
    let outcome = pull(&fixture, policy);
    assert_eq!(outcome.status, PullStatus::Merged);
    assert_eq!(outcome.previous_oid, Some(before.to_string()));
    assert_eq!(outcome.target_oid, Some(target.to_string()));
    let head = fixture.local.head().unwrap().peel_to_commit().unwrap();
    let stock_head = stock.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(outcome.head_oid, Some(head.id().to_string()));
    assert_eq!(head.parent_count(), 2);
    assert_eq!(head.parent_id(0).unwrap(), before);
    assert_eq!(head.parent_id(1).unwrap(), target);
    assert_eq!(head.parent_count(), stock_head.parent_count());
    assert_eq!(head.parent_id(0).unwrap(), stock_head.parent_id(0).unwrap());
    assert_eq!(head.parent_id(1).unwrap(), stock_head.parent_id(1).unwrap());
    assert_eq!(head.tree_id(), stock_head.tree_id());
    assert_ne!(head.id(), target);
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
fn native_rebase_run_refuses_a_paused_rebase_without_losing_staged_resolution() {
    let fixture = BareRemoteFixture::new("rebase-paused-start");
    let (_, upstream) = fixture.diverge();
    let paused = pull(&fixture, PullPolicy::Rebase);
    assert_eq!(paused.status, PullStatus::Paused);
    let repo = &fixture.local;
    assert_eq!(repo.state(), git2::RepositoryState::RebaseInteractive);
    write_file(repo.workdir().unwrap(), TRACKED_FILE, "resolved conflict\n");
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    index.read(true).unwrap();
    assert_eq!(index.len(), 1);
    assert!(!index.has_conflicts());
    let head = repo.head().unwrap().peel_to_commit().unwrap().id();
    let index_before = std::fs::read(repo.path().join("index")).unwrap();
    let worktree_before = std::fs::read(repo.workdir().unwrap().join(TRACKED_FILE)).unwrap();

    let result = git_engine::run_native_rebase(
        path(&fixture),
        &upstream.to_string(),
        &head.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );

    assert!(matches!(result, Err(Error::RebaseInProgress)), "{result:?}");
    assert_eq!(repo.state(), git2::RepositoryState::RebaseInteractive);
    assert!(git_engine::native_rebase_in_progress(path(&fixture)).unwrap());
    assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().id(), head);
    assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), index_before);
    assert_eq!(std::fs::read(repo.workdir().unwrap().join(TRACKED_FILE)).unwrap(), worktree_before);
    let mut index_after = repo.index().unwrap();
    index_after.read(true).unwrap();
    assert_eq!(index_after.len(), 1);
    assert!(!index_after.has_conflicts());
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

    let result = git_engine::pull_branch_aborting_conflicts(
        path(&fixture),
        &PullRequest { policy: PullPolicy::Rebase },
        &Credentials::default(),
        &|| false,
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
fn explicit_rebase_integrates_disjoint_local_work() {
    let fixture = BareRemoteFixture::new("pull-rebase");
    configure_committer(&fixture.local);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    write_file(fixture.local.workdir().unwrap(), "local.txt", "local\n");
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new("local.txt")).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, "local", Some(before));
    let target = fixture.advance_remote();
    let outcome = pull(&fixture, PullPolicy::Rebase);
    assert_eq!(outcome.status, PullStatus::Rebased);
    let head = fixture.local.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_id(0).unwrap(), target);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join("local.txt")).unwrap(),
        "local\n"
    );
}

#[test]
fn configured_rebase_preserves_unrelated_uncommitted_edit() {
    const LOCAL_FILE: &str = "local-edit.txt";
    const LOCAL_COMMIT_FILE: &str = "local-commit.txt";
    const BASE_CONTENT: &str = "base\n";
    const EDITED_CONTENT: &str = "uncommitted edit\n";
    const FILE_MODE: i32 = 0o100644;
    let fixture = BareRemoteFixture::new("pull-rebase-unrelated-edit");
    configure_committer(&fixture.local);
    fixture.local.config().unwrap().set_bool("pull.rebase", true).unwrap();
    let parent = fixture.remote.head().unwrap().peel_to_commit().unwrap();
    let blob = fixture.remote.blob(BASE_CONTENT.as_bytes()).unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.insert(LOCAL_FILE, blob, FILE_MODE).unwrap();
    let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
    let signature = common::test_signature();
    fixture
        .remote
        .commit(Some(MAIN_REF), &signature, &signature, "base file", &tree, &[&parent])
        .unwrap();
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    write_file(fixture.local.workdir().unwrap(), LOCAL_COMMIT_FILE, "local commit\n");
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    index.add_path(Path::new(LOCAL_COMMIT_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, "local", Some(before));
    write_file(fixture.local.workdir().unwrap(), LOCAL_FILE, EDITED_CONTENT);
    let target = fixture.advance_remote();

    let policy = git_engine::configured_pull_policy(
        path(&fixture),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
    .unwrap();
    assert_eq!(policy, PullPolicy::Rebase);
    let outcome = pull(&fixture, policy);

    assert_eq!(outcome.status, PullStatus::Rebased);
    assert_eq!(
        fixture.local.head().unwrap().peel_to_commit().unwrap().parent_id(0).unwrap(),
        target
    );
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(LOCAL_FILE)).unwrap(),
        EDITED_CONTENT
    );
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(LOCAL_COMMIT_FILE)).unwrap(),
        "local commit\n"
    );
}

#[test]
fn divergent_rebase_preserves_local_edit_to_replayed_path() {
    const DIRTY_CONTENT: &str = "dirty replayed file\n";
    let fixture = BareRemoteFixture::new("pull-rebase-dirty-replay");
    configure_committer(&fixture.local);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    write_file(fixture.local.workdir().unwrap(), "local.txt", "committed local\n");
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new("local.txt")).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, "local", Some(before));
    write_file(fixture.local.workdir().unwrap(), "local.txt", DIRTY_CONTENT);
    fixture.advance_remote();
    let head = fixture.local.refname_to_id(MAIN_REF).unwrap();

    let outcome = pull(&fixture, PullPolicy::Rebase);

    assert_eq!(outcome.status, PullStatus::Rebased);
    let rebased = fixture.local.head().unwrap().peel_to_commit().unwrap();
    assert_ne!(rebased.id(), head);
    assert_eq!(rebased.parent_id(0).unwrap(), fixture.remote.refname_to_id(MAIN_REF).unwrap());
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join("local.txt")).unwrap(),
        DIRTY_CONTENT
    );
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
        configure_committer(repository);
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

    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock_path)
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
fn divergent_rebase_stages_disjoint_edit_without_reversing_remote_change() {
    const BASE_CONTENT: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";
    const LOCAL_CONTENT: &str = "local\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";
    const REMOTE_CONTENT: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nremote\n";
    const MERGED_CONTENT: &str = "local\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nremote\n";
    const LOCAL_FILE: &str = "local.txt";
    const FILE_MODE: i32 = 0o100644;
    let fixture = BareRemoteFixture::new("pull-rebase-staged-same-file");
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
    configure_committer(&fixture.local);
    let before = fixture.local.head().unwrap().target().unwrap();
    write_file(fixture.local.workdir().unwrap(), LOCAL_FILE, "committed local\n");
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    index.add_path(Path::new(LOCAL_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, "local commit", Some(before));
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, LOCAL_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    let parent = fixture.remote.head().unwrap().peel_to_commit().unwrap();
    let blob = fixture.remote.blob(REMOTE_CONTENT.as_bytes()).unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.insert(TRACKED_FILE, blob, FILE_MODE).unwrap();
    let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
    let target = fixture
        .remote
        .commit(Some(MAIN_REF), &signature, &signature, "remote edit", &tree, &[&parent])
        .unwrap();

    let outcome = pull(&fixture, PullPolicy::Rebase);

    assert_eq!(outcome.status, PullStatus::Rebased);
    assert_eq!(
        fixture.local.head().unwrap().peel_to_commit().unwrap().parent_id(0).unwrap(),
        target
    );
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        MERGED_CONTENT
    );
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    let indexed = index.get_path(Path::new(TRACKED_FILE), 0).unwrap();
    assert_eq!(fixture.local.find_blob(indexed.id).unwrap().content(), MERGED_CONTENT.as_bytes());
    assert_ne!(fixture.local.find_blob(indexed.id).unwrap().content(), LOCAL_CONTENT.as_bytes());
}

#[test]
fn divergent_rebase_stages_edit_at_remote_renamed_path() {
    const OLD_FILE: &str = "original.txt";
    const NEW_FILE: &str = "renamed.txt";
    const LOCAL_FILE: &str = "local.txt";
    const BASE_CONTENT: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";
    const STAGED_CONTENT: &str = "local\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";
    const FILE_MODE: i32 = 0o100644;
    let fixture = BareRemoteFixture::new("pull-rebase-staged-remote-rename");
    let parent = fixture.remote.head().unwrap().peel_to_commit().unwrap();
    let blob = fixture.remote.blob(BASE_CONTENT.as_bytes()).unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.insert(OLD_FILE, blob, FILE_MODE).unwrap();
    let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
    let signature = common::test_signature();
    fixture
        .remote
        .commit(Some(MAIN_REF), &signature, &signature, "add original", &tree, &[&parent])
        .unwrap();
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
    configure_committer(&fixture.local);
    let before = fixture.local.head().unwrap().target().unwrap();
    write_file(fixture.local.workdir().unwrap(), LOCAL_FILE, "local commit\n");
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    index.add_path(Path::new(LOCAL_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, "local", Some(before));
    write_file(fixture.local.workdir().unwrap(), OLD_FILE, STAGED_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    index.add_path(Path::new(OLD_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    let parent = fixture.remote.head().unwrap().peel_to_commit().unwrap();
    let mut builder = fixture.remote.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.remove(OLD_FILE).unwrap();
    builder.insert(NEW_FILE, blob, FILE_MODE).unwrap();
    let tree = fixture.remote.find_tree(builder.write().unwrap()).unwrap();
    let target = fixture
        .remote
        .commit(Some(MAIN_REF), &signature, &signature, "rename original", &tree, &[&parent])
        .unwrap();

    let outcome = pull(&fixture, PullPolicy::Rebase);

    assert_eq!(outcome.status, PullStatus::Rebased);
    assert_eq!(
        fixture.local.head().unwrap().peel_to_commit().unwrap().parent_id(0).unwrap(),
        target
    );
    let mut index = fixture.local.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new(OLD_FILE), 0).is_none());
    let staged = index.get_path(Path::new(NEW_FILE), 0).unwrap();
    assert_eq!(fixture.local.find_blob(staged.id).unwrap().content(), STAGED_CONTENT.as_bytes());
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(NEW_FILE)).unwrap(),
        STAGED_CONTENT
    );
}

#[test]
fn divergent_rebase_preserves_staged_and_unstaged_versions() {
    const STAGED_FILE: &str = "staged.txt";
    const STAGED_CONTENT: &str = "staged edit\n";
    const WORKTREE_CONTENT: &str = "unstaged edit\n";
    const LOCAL_FILE: &str = "local.txt";
    const LOCAL_CONTENT: &str = "local commit\n";
    let fixture = BareRemoteFixture::new("pull-rebase-staged-edit");
    configure_committer(&fixture.local);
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
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock_path)
        .arg("pull")
        .arg("--ff-only")
        .output()
        .unwrap();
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
    let request = PullRequest { policy: PullPolicy::Rebase };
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
fn remote_failure_is_reported_without_resetting_the_checkout() {
    let fixture = BareRemoteFixture::new("pull-failure");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    fixture.local.remote_set_url("origin", "https://secret:token@127.0.0.1:1/repo").unwrap();
    let error = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Transport { .. }), "expected typed transport error: {error:?}");
    assert!(!error.to_string().contains("secret"));
    assert!(!error.to_string().contains("token"));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
}

fn retained_pause(fixture: &BareRemoteFixture) -> shared_types::RebasePause {
    let listing = git_engine::list_rebase_recoveries(path(fixture)).unwrap();
    assert_eq!(listing.entries.len(), 1);
    match listing.entries.into_iter().next().unwrap() {
        shared_types::RebaseRecoveryEntry::Available(recovery) => {
            assert!(recovery.can_continue);
            recovery.execution.pause.unwrap()
        }
        other => panic!("expected usable publication recovery: {other:?}"),
    }
}

#[test]
fn fast_forward_respects_concurrent_head_lock_and_can_retry_publication() {
    let fixture = BareRemoteFixture::new("pull-head-lock");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let original_bytes =
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap();
    let target = fixture.advance_remote();
    let concurrent = git2::Repository::open(path(&fixture)).unwrap();
    let mut checkout_transaction = concurrent.transaction().unwrap();
    checkout_transaction.lock_ref("HEAD").unwrap();
    let error = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Rebase { .. }));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        original_bytes
    );
    let pause = retained_pause(&fixture);
    drop(checkout_transaction);
    let completed = git_engine::continue_rebase_plan(
        path(&fixture),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(completed.sequencer_head_oid, target.to_string());
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
    assert!(git_engine::list_rebase_recoveries(path(&fixture)).unwrap().entries.is_empty());
}

#[test]
fn checkout_switch_during_fetch_cannot_publish_into_the_other_branch() {
    let fixture = BareRemoteFixture::new("pull-head-switch");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let original_bytes =
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap();
    fixture.local.branch("other", &fixture.local.find_commit(before).unwrap(), false).unwrap();
    let target = fixture.advance_remote();
    let switched = std::cell::Cell::new(false);
    let outcome = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| {
            if fixture.local.refname_to_id("refs/remotes/origin/main").unwrap() == target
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
    assert_eq!(fixture.local.head().unwrap().name().unwrap(), "refs/heads/other");
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    assert_eq!(fixture.local.refname_to_id("refs/heads/other").unwrap(), before);
    assert_eq!(
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        original_bytes
    );
}

#[test]
fn fast_forward_ref_publication_failure_retains_a_discoverable_retry() {
    let fixture = BareRemoteFixture::new("pull-publication-failure");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let target = fixture.advance_remote();
    let log_path = fixture.local.path().join("logs").join(MAIN_REF);
    let log = std::fs::read(&log_path).unwrap();
    std::fs::remove_file(&log_path).unwrap();
    std::fs::create_dir(&log_path).unwrap();
    std::fs::write(log_path.join("blocker"), "injected publication failure").unwrap();
    let error = git_engine::pull_branch(
        path(&fixture),
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &Credentials::default(),
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Rebase { .. }));
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), before);
    let reopened = git2::Repository::open(path(&fixture)).unwrap();
    assert_eq!(
        reopened.index().unwrap().write_tree().unwrap(),
        reopened.find_commit(target).unwrap().tree_id()
    );
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        REMOTE_CONTENT
    );
    let pause = retained_pause(&fixture);
    std::fs::remove_dir_all(&log_path).unwrap();
    std::fs::write(&log_path, log).unwrap();
    let completed = git_engine::continue_rebase_plan(
        path(&fixture),
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(completed.sequencer_head_oid, target.to_string());
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
    assert!(git_engine::list_rebase_recoveries(path(&fixture)).unwrap().entries.is_empty());
}

#[test]
fn fast_forward_preserves_unrelated_ignored_files() {
    let fixture = BareRemoteFixture::new("pull-ignored-noncollision");
    let ignored = fixture.local.workdir().unwrap().join("build-cache.bin");
    std::fs::write(fixture.local.path().join("info/exclude"), "build-cache.bin\n").unwrap();
    std::fs::write(&ignored, b"local ignored bytes").unwrap();
    assert!(fixture.local.is_path_ignored(Path::new("build-cache.bin")).unwrap());
    let target = fixture.advance_remote();
    let outcome = pull(&fixture, PullPolicy::FastForwardOnly);
    assert_eq!(outcome.status, PullStatus::FastForwarded);
    assert_eq!(fixture.local.refname_to_id(MAIN_REF).unwrap(), target);
    assert_eq!(std::fs::read(&ignored).unwrap(), b"local ignored bytes");
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        REMOTE_CONTENT
    );
    let including_ignored = fixture.local.statuses(None).unwrap();
    assert_eq!(including_ignored.len(), 1);
    let ignored_entry = including_ignored.get(0).unwrap();
    assert_eq!(ignored_entry.status(), git2::Status::IGNORED);
    assert_eq!(ignored_entry.path().unwrap(), "build-cache.bin");
    let mut tracked_options = git2::StatusOptions::new();
    tracked_options.include_untracked(true).recurse_untracked_dirs(true).include_ignored(false);
    assert_eq!(fixture.local.statuses(Some(&mut tracked_options)).unwrap().len(), 0);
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
        &PullRequest { policy: PullPolicy::FastForwardOnly },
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
        &PullRequest { policy: PullPolicy::FastForwardOnly },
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

#[test]
fn pull_remote_name_reads_the_configured_upstream_remote_or_none() {
    let fixture = BareRemoteFixture::new("pull-remote-name");
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    assert_eq!(
        git_engine::pull_remote_name(
            path(&fixture),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap()
        .as_deref(),
        Some("origin")
    );
    let origin_url = fixture.local.find_remote("origin").unwrap().url().unwrap().to_owned();
    fixture.local.remote("mirror", &origin_url).unwrap();
    fixture.local.config().unwrap().set_str("branch.main.remote", "mirror").unwrap();
    assert_eq!(
        git_engine::pull_remote_name(
            path(&fixture),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap()
        .as_deref(),
        Some("mirror")
    );
    fixture.local.set_head_detached(before).unwrap();
    assert_eq!(
        git_engine::pull_remote_name(
            path(&fixture),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        None
    );
    fixture.local.set_head(MAIN_REF).unwrap();
    fixture.local.find_branch("main", git2::BranchType::Local).unwrap().set_upstream(None).unwrap();
    assert_eq!(
        git_engine::pull_remote_name(
            path(&fixture),
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        None
    );
}

#[test]
fn caller_pull_remote_name_rejects_oversized_config_output() {
    let fixture = BareRemoteFixture::new("caller-pull-output-limit");
    let oversized_remote = "x".repeat(PULL_CONFIG_OUTPUT_LIMIT_BYTES + 1);
    assert!(oversized_remote.len() > PULL_CONFIG_OUTPUT_LIMIT_BYTES);
    fixture.local.config().unwrap().set_str(CALLER_PULL_REMOTE_CONFIG, &oversized_remote).unwrap();

    let error = git_engine::pull_remote_name(
        path(&fixture),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Error::OutputLimitExceeded {
            operation: "read_pull_config",
            limit: PULL_CONFIG_OUTPUT_LIMIT_BYTES,
        }
    ));
}

fn branch_reflog_messages(fixture: &BareRemoteFixture) -> Vec<String> {
    let reflog = fixture.local.reflog(MAIN_REF).unwrap();
    reflog.iter().map(|entry| entry.message().unwrap().unwrap().to_owned()).collect()
}

fn assert_no_ticket_ids(messages: &[String]) {
    assert!(!messages.is_empty());
    assert!(messages.iter().all(|message| !message.contains(TICKET_ID_MARKER)), "{messages:?}");
}

#[test]
fn clean_fast_forward_pull_writes_git_compatible_reflog_message() {
    let fixture = BareRemoteFixture::new("pull-reflog-fast-forward");
    let entries_before = branch_reflog_messages(&fixture).len();
    fixture.advance_remote();
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
    let messages = branch_reflog_messages(&fixture);
    assert!(messages.len() > entries_before);
    assert_eq!(messages[0], FAST_FORWARD_REFLOG);
    assert_no_ticket_ids(&messages);
}

#[test]
fn dirty_fast_forward_pull_writes_git_compatible_reflog_message() {
    let fixture = BareRemoteFixture::new("pull-reflog-dirty-fast-forward");
    let entries_before = branch_reflog_messages(&fixture).len();
    write_file(fixture.local.workdir().unwrap(), UNTRACKED_FILE, UNTRACKED_CONTENT);
    fixture.advance_remote();
    assert_eq!(pull(&fixture, PullPolicy::FastForwardOnly).status, PullStatus::FastForwarded);
    let messages = branch_reflog_messages(&fixture);
    assert!(messages.len() > entries_before);
    assert_eq!(messages[0], FAST_FORWARD_REFLOG);
    assert_no_ticket_ids(&messages);
}

#[test]
fn rebase_pull_writes_git_style_pull_rebase_finish_reflog_message() {
    let fixture = BareRemoteFixture::new("pull-reflog-rebase");
    configure_committer(&fixture.local);
    let before = fixture.local.refname_to_id(MAIN_REF).unwrap();
    write_file(fixture.local.workdir().unwrap(), "local.txt", "local\n");
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new("local.txt")).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, "local", Some(before));
    let entries_before = branch_reflog_messages(&fixture).len();
    fixture.advance_remote();
    assert_eq!(pull(&fixture, PullPolicy::Rebase).status, PullStatus::Rebased);
    let messages = branch_reflog_messages(&fixture);
    assert!(messages.len() > entries_before);
    assert!(messages[0].starts_with(PULL_REBASE_FINISH_REFLOG_PREFIX), "{messages:?}");
    assert_no_ticket_ids(&messages);
}

fn pause_on_conflicting_pull_rebase(fixture: &BareRemoteFixture) {
    configure_committer(&fixture.local);
    fixture.diverge();
    assert_eq!(pull(fixture, PullPolicy::Rebase).status, PullStatus::Paused);
    assert_eq!(fixture.local.state(), git2::RepositoryState::RebaseInteractive);
    assert!(!git_engine::get_merge_conflicts(path(fixture)).unwrap().is_empty());
}

#[test]
fn continuing_a_conflicted_pull_rebase_keeps_the_pull_reflog_action() {
    let fixture = BareRemoteFixture::new("pull-reflog-rebase-continue");
    pause_on_conflicting_pull_rebase(&fixture);
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, RESOLVED_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    git_engine::continue_native_rebase(
        path(&fixture),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(fixture.local.state(), git2::RepositoryState::Clean);
    let messages = branch_reflog_messages(&fixture);
    assert!(messages[0].starts_with(PULL_REBASE_FINISH_REFLOG_PREFIX), "{messages:?}");
    assert_no_ticket_ids(&messages);
}

#[test]
fn skipping_a_conflicted_pull_rebase_commit_keeps_the_pull_reflog_action() {
    let fixture = BareRemoteFixture::new("pull-reflog-rebase-skip");
    pause_on_conflicting_pull_rebase(&fixture);
    git_engine::skip_native_rebase(
        path(&fixture),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(fixture.local.state(), git2::RepositoryState::Clean);
    let messages = branch_reflog_messages(&fixture);
    assert!(messages[0].starts_with(PULL_REBASE_FINISH_REFLOG_PREFIX), "{messages:?}");
    assert_no_ticket_ids(&messages);
}

#[test]
fn replayed_subject_containing_the_start_marker_keeps_the_pull_reflog_action() {
    let fixture = BareRemoteFixture::new("pull-reflog-rebase-start-marker-subject");
    configure_committer(&fixture.local);
    let parent = fixture.local.head().unwrap().target().unwrap();
    write_file(fixture.local.workdir().unwrap(), START_MARKER_FILE, "marker\n");
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(START_MARKER_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    commit_all(&fixture.local, START_MARKER_SUBJECT, Some(parent));
    pause_on_conflicting_pull_rebase(&fixture);
    let paused_messages = head_reflog_messages(&fixture);
    assert!(
        paused_messages.iter().any(|message| message.contains(START_MARKER_SUBJECT)),
        "{paused_messages:?}"
    );
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, RESOLVED_CONTENT);
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    git_engine::continue_native_rebase(
        path(&fixture),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(fixture.local.state(), git2::RepositoryState::Clean);
    let messages = branch_reflog_messages(&fixture);
    assert!(messages[0].starts_with(PULL_REBASE_FINISH_REFLOG_PREFIX), "{messages:?}");
    assert_no_ticket_ids(&messages);
}

fn head_reflog_messages(fixture: &BareRemoteFixture) -> Vec<String> {
    let reflog = fixture.local.reflog(HEAD_REFERENCE).unwrap();
    reflog.iter().map(|entry| entry.message().unwrap().unwrap().to_owned()).collect()
}
