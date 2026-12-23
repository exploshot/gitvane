#![cfg(unix)]

use std::path::Path;

use shared_errors::{Error, SwitchMutationRefusal};
use shared_types::{
    CheckoutRequest, DirtySwitchAnalysisRequest, DirtySwitchKind, SwitchChangesChoice,
    SwitchWithChangesRequest,
};
use test_support::{git, write_file};

use crate::common::script_fixture;

const MAIN_BRANCH: &str = "main";
const TARGET_BRANCH: &str = "target";
const README_FILE: &str = "README.md";
const README_BODY: &str = "line1\nline2\nline3\n";
const LOCAL_README_BODY: &str = "LOCAL-line1\nline2\nline3\n";
const TARGET_README_BODY: &str = "TARGET-line1\nline2\nline3\n";
const OTHER_FILE: &str = "other.txt";
const OTHER_BODY: &str = "other content\n";
const UNTRACKED_FILE: &str = "untracked.txt";
const UNTRACKED_BODY: &str = "pre-existing untracked\n";
const SCRATCH_FILE: &str = "scratch.txt";
const SCRATCH_BODY: &str = "fresh dirt\n";
const FAILING_HOOK_SCRIPT: &str = "#!/bin/sh\nexit 1\n";

struct Fixture {
    directory: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("tempdir exists");
        git(directory.path(), &["init", "-q", "-b", MAIN_BRANCH]);
        git(directory.path(), &["config", "user.name", "Test"]);
        git(directory.path(), &["config", "user.email", "test@example.test"]);
        write_file(directory.path(), README_FILE, README_BODY);
        git(directory.path(), &["add", "."]);
        git(directory.path(), &["commit", "-qm", "root commit"]);
        Self { directory }
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }

    fn path_argument(&self) -> String {
        self.path().to_string_lossy().to_string()
    }

    fn head_oid(&self) -> String {
        git(self.path(), &["rev-parse", "HEAD"])
    }

    fn branch_tip(&self, branch: &str) -> String {
        git(self.path(), &["rev-parse", branch])
    }

    fn read_readme(&self) -> String {
        std::fs::read_to_string(self.path().join(README_FILE)).expect("readme is readable")
    }

    fn stash_count(&self) -> usize {
        git_engine::list_stashes(&self.path_argument()).expect("stash list reads").entries.len()
    }

    fn create_target_adding_file(&self) {
        git(self.path(), &["branch", TARGET_BRANCH, MAIN_BRANCH]);
        git(self.path(), &["checkout", "-q", TARGET_BRANCH]);
        write_file(self.path(), OTHER_FILE, OTHER_BODY);
        git(self.path(), &["add", "."]);
        git(self.path(), &["commit", "-qm", "add other file"]);
        git(self.path(), &["checkout", "-q", MAIN_BRANCH]);
    }

    fn create_target_changing_readme(&self) {
        git(self.path(), &["branch", TARGET_BRANCH, MAIN_BRANCH]);
        git(self.path(), &["checkout", "-q", TARGET_BRANCH]);
        write_file(self.path(), README_FILE, TARGET_README_BODY);
        git(self.path(), &["add", "."]);
        git(self.path(), &["commit", "-qm", "change readme on target"]);
        git(self.path(), &["checkout", "-q", MAIN_BRANCH]);
    }

    fn install_failing_post_checkout_hook(&self) {
        let hooks = self.path().join("custom-hooks");
        std::fs::create_dir(&hooks).expect("hook directory is creatable");
        script_fixture::write_executable(&hooks.join("post-checkout"), FAILING_HOOK_SCRIPT);
        git(self.path(), &["config", "core.hooksPath", hooks.to_str().expect("UTF-8 path")]);
    }
}

fn request(
    target: &str,
    choice: SwitchChangesChoice,
    include_untracked: bool,
    expected_head_oid: String,
) -> SwitchWithChangesRequest {
    SwitchWithChangesRequest {
        target: target.to_owned(),
        choice,
        include_untracked,
        expected_head_oid,
    }
}

#[test]
fn stash_and_switch_restores_stash_when_post_checkout_hook_fails() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    fixture.install_failing_post_checkout_hook();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();
    let target_tip = fixture.branch_tip(TARGET_BRANCH);

    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, head_oid),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SwitchMutationRefused {
                reason: SwitchMutationRefusal::CheckoutFailedRestored { .. },
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(fixture.read_readme(), LOCAL_README_BODY, "the stash must be reapplied");
    assert_eq!(fixture.stash_count(), 0, "a fully restored stash must be removed");
    assert_eq!(
        fixture.head_oid(),
        target_tip,
        "the checkout itself must have completed before the hook ran"
    );
}

#[test]
fn stash_and_switch_refuses_untracked_overwrite_without_consent() {
    let fixture = Fixture::new();
    git(fixture.path(), &["branch", TARGET_BRANCH, MAIN_BRANCH]);
    git(fixture.path(), &["checkout", "-q", TARGET_BRANCH]);
    write_file(fixture.path(), UNTRACKED_FILE, OTHER_BODY);
    git(fixture.path(), &["add", "."]);
    git(fixture.path(), &["commit", "-qm", "add blocked file"]);
    git(fixture.path(), &["checkout", "-q", MAIN_BRANCH]);
    write_file(fixture.path(), UNTRACKED_FILE, UNTRACKED_BODY);
    let head_oid = fixture.head_oid();

    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, head_oid),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    match error {
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::UntrackedConsentRequired { paths },
            ..
        } => assert_eq!(paths, vec![UNTRACKED_FILE.to_owned()]),
        other => panic!("expected UntrackedConsentRequired, got {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(fixture.path().join(UNTRACKED_FILE)).expect("file readable"),
        UNTRACKED_BODY,
        "the untracked file must be untouched when consent was not given"
    );
    assert_eq!(fixture.stash_count(), 0, "no stash must be created before consent is given");
}

#[test]
fn switch_with_changes_refuses_stale_head() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let stale_oid = fixture.branch_tip(TARGET_BRANCH);

    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, stale_oid),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SwitchMutationRefused { reason: SwitchMutationRefusal::StaleHead, .. }
        ),
        "{error:?}"
    );
    assert_eq!(
        fixture.read_readme(),
        LOCAL_README_BODY,
        "a refused switch must not touch the worktree"
    );
    assert_eq!(fixture.stash_count(), 0, "a refused switch must not create a stash");
}

#[test]
fn carry_refuses_when_tracked_changes_conflict_with_target() {
    let fixture = Fixture::new();
    fixture.create_target_changing_readme();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::Carry, false, head_oid.clone()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SwitchMutationRefused { reason: SwitchMutationRefusal::CarryUnavailable, .. }
        ),
        "{error:?}"
    );
    assert_eq!(
        fixture.read_readme(),
        LOCAL_README_BODY,
        "a refused carry must not touch the worktree"
    );
    assert_eq!(fixture.head_oid(), head_oid, "a refused carry must not move HEAD");
    assert_eq!(fixture.stash_count(), 0, "a refused carry must not create a stash");
}

#[test]
fn stash_and_switch_keeps_stash_when_restore_conflicts() {
    let fixture = Fixture::new();
    fixture.create_target_changing_readme();
    fixture.install_failing_post_checkout_hook();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, head_oid),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    let kept_oid = match error {
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::CheckoutFailedStashKept { stash_oid, .. },
            ..
        } => stash_oid,
        other => panic!("expected CheckoutFailedStashKept, got {other:?}"),
    };
    let listing = git_engine::list_stashes(&fixture.path_argument()).expect("stash list reads");
    assert_eq!(listing.entries.len(), 1, "a conflicted restore must keep the stash");
    assert_eq!(listing.entries[0].oid, kept_oid, "the kept stash must match the reported oid");
}

#[test]
fn checkout_resuming_switch_applies_pending_return_stash_when_clean() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    let outcome = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndReturn, false, head_oid),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("stash and return switch succeeds");
    assert!(outcome.stash.is_some(), "a stash must be created for stash-and-return");
    assert_eq!(fixture.stash_count(), 1, "the stash must remain while away from the branch");

    let returning = git_engine::checkout_resuming_switch(
        &fixture.path_argument(),
        &CheckoutRequest { target: MAIN_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("returning to the original branch succeeds");

    let switch_return = returning.switch_return.expect("a pending return must be reported");
    assert!(switch_return.applied, "a clean return must apply the waiting stash");
    assert_eq!(fixture.read_readme(), LOCAL_README_BODY, "the local change must be restored");
    assert_eq!(fixture.stash_count(), 0, "an applied return stash must be removed");
}

#[test]
fn checkout_resuming_switch_keeps_pending_return_stash_when_dirty() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndReturn, false, head_oid),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("stash and return switch succeeds");

    write_file(fixture.path(), SCRATCH_FILE, SCRATCH_BODY);

    let returning = git_engine::checkout_resuming_switch(
        &fixture.path_argument(),
        &CheckoutRequest { target: MAIN_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("returning to the original branch succeeds even when dirty");

    let switch_return = returning.switch_return.expect("a pending return must still be reported");
    assert!(!switch_return.applied, "a dirty return must not apply the waiting stash");
    assert_eq!(fixture.stash_count(), 1, "the stash must be kept when the return is not clean");
}

#[test]
fn analyze_dirty_switch_reports_no_blockers_for_an_unchanged_target() {
    let fixture = Fixture::new();

    let analysis = git_engine::analyze_dirty_switch(
        &fixture.path_argument(),
        &DirtySwitchAnalysisRequest {
            kind: DirtySwitchKind::Checkout,
            target: MAIN_BRANCH.to_owned(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("analysis succeeds");

    assert!(analysis.is_none(), "switching to the current branch must report no blockers");
}
