#![cfg(unix)]

use std::path::Path;

use git2::{Repository, Signature};
use shared_errors::{Error, SwitchMutationRefusal};
use shared_types::{
    CheckoutRequest, DirtySwitchAnalysisRequest, SwitchChangesChoice, SwitchReturnStatus,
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

    fn stash_oids(&self) -> Vec<String> {
        git_engine::list_stashes(&self.path_argument())
            .expect("stash list reads")
            .entries
            .into_iter()
            .map(|entry| entry.oid)
            .collect()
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
    expected_head_oid: Option<String>,
) -> SwitchWithChangesRequest {
    SwitchWithChangesRequest {
        target: target.to_owned(),
        choice,
        include_untracked,
        expected_head_oid,
    }
}

#[test]
fn stash_and_switch_succeeds_and_reports_a_failing_post_checkout_hook() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    fixture.install_failing_post_checkout_hook();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();
    let target_tip = fixture.branch_tip(TARGET_BRANCH);

    let outcome = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, Some(head_oid)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("a failing post-checkout hook must not fail the switch");

    assert_eq!(
        outcome.checkout.head_oid.as_deref(),
        Some(target_tip.as_str()),
        "HEAD must land on the target"
    );
    assert_eq!(fixture.head_oid(), target_tip, "the switch itself must have completed");
    assert!(
        outcome.checkout.post_checkout_warning.is_some(),
        "the hook failure must be reported in the outcome, not as an error"
    );
    assert_eq!(fixture.stash_count(), 1, "stash-and-switch must leave the stash kept, not applied");
    assert_eq!(
        fixture.read_readme(),
        README_BODY,
        "the target's own content lands; the local change stays in the stash"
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
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, Some(head_oid)),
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
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, Some(stale_oid)),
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
        &request(TARGET_BRANCH, SwitchChangesChoice::Carry, false, Some(head_oid.clone())),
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
fn checkout_resuming_switch_applies_pending_return_stash_when_clean() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    let outcome = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndReturn, false, Some(head_oid)),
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
    assert_eq!(switch_return.status, SwitchReturnStatus::Applied, "a clean return must apply");
    assert_eq!(fixture.read_readme(), LOCAL_README_BODY, "the local change must be restored");
    assert_eq!(fixture.stash_count(), 0, "an applied return stash must be removed");
}

#[test]
fn checkout_resuming_switch_applies_pending_return_despite_an_unrelated_untracked_file() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndReturn, false, Some(head_oid)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("stash and return switch succeeds");

    write_file(fixture.path(), SCRATCH_FILE, SCRATCH_BODY);

    let returning = git_engine::checkout_resuming_switch(
        &fixture.path_argument(),
        &CheckoutRequest { target: MAIN_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("returning to the original branch succeeds even with an unrelated untracked file");

    let switch_return = returning.switch_return.expect("a pending return must still be reported");
    assert_eq!(
        switch_return.status,
        SwitchReturnStatus::Applied,
        "an untracked file that is not in the way must not block the return"
    );
    assert_eq!(fixture.read_readme(), LOCAL_README_BODY, "the local change must be restored");
    assert_eq!(fixture.stash_count(), 0, "an applied return stash must be removed");
    assert_eq!(
        std::fs::read_to_string(fixture.path().join(SCRATCH_FILE)).expect("file readable"),
        SCRATCH_BODY,
        "the unrelated untracked file must be left exactly as it was"
    );
}

#[test]
fn switch_return_applies_the_recorded_stash_even_after_its_index_shifts() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    let outcome = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndReturn, false, Some(head_oid)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("stash and return switch succeeds");
    let recorded_oid = outcome.stash.expect("a stash is recorded").oid;

    write_file(fixture.path(), SCRATCH_FILE, SCRATCH_BODY);
    git(fixture.path(), &["add", SCRATCH_FILE]);
    git(fixture.path(), &["stash", "push", "-q", "-m", "decoy"]);
    assert_eq!(fixture.stash_count(), 2, "a decoy stash must now sit ahead of the recorded one");
    assert_ne!(
        fixture.stash_oids().first().expect("a newest stash exists"),
        &recorded_oid,
        "the decoy, not the recorded stash, must now be newest"
    );

    let returning = git_engine::checkout_resuming_switch(
        &fixture.path_argument(),
        &CheckoutRequest { target: MAIN_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("returning succeeds even after the recorded stash's index shifted");

    let switch_return = returning.switch_return.expect("a pending return must be reported");
    assert_eq!(switch_return.stash_oid, recorded_oid, "the reported identity must be the oid");
    assert_eq!(
        switch_return.status,
        SwitchReturnStatus::Applied,
        "the recorded stash, not the decoy, must be the one applied"
    );
    assert_eq!(fixture.read_readme(), LOCAL_README_BODY, "the local change must be restored");
    let remaining = fixture.stash_oids();
    assert_eq!(remaining.len(), 1, "only the decoy must remain");
    assert!(!remaining.contains(&recorded_oid), "the recorded stash must have been removed");
}

#[test]
fn switch_return_marker_is_private_to_its_own_worktree() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndReturn, false, Some(head_oid)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("stash and return switch succeeds");
    assert_eq!(fixture.stash_count(), 1);

    let linked = tempfile::tempdir().expect("linked worktree tempdir exists");
    std::fs::remove_dir(linked.path()).expect("placeholder directory is removable");
    let base_commit = fixture.branch_tip(TARGET_BRANCH);
    git(
        fixture.path(),
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.path().to_str().expect("UTF-8 path"),
            &base_commit,
        ],
    );

    let returning = git_engine::checkout_resuming_switch(
        &linked.path().to_string_lossy(),
        &CheckoutRequest { target: MAIN_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("checking main out in the linked worktree succeeds");

    assert!(
        returning.switch_return.is_none(),
        "a marker recorded in one worktree must not resume in another"
    );
    assert_eq!(
        fixture.stash_count(),
        1,
        "the other worktree's stash must stay exactly where it was"
    );
}

#[test]
fn switch_return_is_dropped_when_the_branch_is_deleted_and_recreated() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndReturn, false, Some(head_oid)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("stash and return switch succeeds");

    git(fixture.path(), &["checkout", "-q", "--orphan", "temp-unrelated"]);
    git(fixture.path(), &["commit", "-q", "--allow-empty", "-m", "unrelated history"]);
    let unrelated_oid = fixture.head_oid();
    git(fixture.path(), &["checkout", "-q", TARGET_BRANCH]);
    git(fixture.path(), &["branch", "-D", MAIN_BRANCH]);
    git(fixture.path(), &["branch", MAIN_BRANCH, &unrelated_oid]);
    git(fixture.path(), &["branch", "-D", "temp-unrelated"]);

    let returning = git_engine::checkout_resuming_switch(
        &fixture.path_argument(),
        &CheckoutRequest { target: MAIN_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("checking out the recreated branch succeeds");

    let switch_return = returning.switch_return.expect("the drop must still be reported");
    assert_eq!(
        switch_return.status,
        SwitchReturnStatus::Kept,
        "an unrelated recreated branch must not receive the old stash"
    );
    assert_eq!(
        fixture.stash_count(),
        1,
        "the stash must be kept, not applied to the wrong history"
    );

    git_engine::checkout_resuming_switch(
        &fixture.path_argument(),
        &CheckoutRequest { target: TARGET_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("switching away again succeeds");
    let returning_again = git_engine::checkout_resuming_switch(
        &fixture.path_argument(),
        &CheckoutRequest { target: MAIN_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("checking the recreated branch out again succeeds");
    assert!(returning_again.switch_return.is_none(), "the dropped marker must not come back");
}

#[test]
fn switch_with_changes_refuses_a_dirty_submodule_alongside_another_change() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    let library = tempfile::tempdir().expect("library tempdir exists");
    let library_repo = Repository::init(library.path()).expect("library repo inits");
    write_file(library.path(), "lib.txt", "v1\n");
    let mut index = library_repo.index().expect("library index opens");
    index.add_path(Path::new("lib.txt")).expect("library file is addable");
    index.write().expect("library index writes");
    let tree = library_repo
        .find_tree(index.write_tree().expect("library tree writes"))
        .expect("library tree readable");
    let signature = Signature::now("Library", "library@example.test").expect("signature is valid");
    library_repo
        .commit(Some("HEAD"), &signature, &signature, "library commit", &tree, &[])
        .expect("library commit succeeds");

    let repo = Repository::open(fixture.path()).expect("fixture repo opens");
    let source = library.path().to_str().expect("UTF-8 library path").to_owned();
    let mut submodule =
        repo.submodule(&source, Path::new("lib"), true).expect("submodule registers");
    std::fs::remove_dir_all(fixture.path().join("lib")).expect("placeholder dir is removable");
    Repository::clone(&source, fixture.path().join("lib")).expect("submodule clones");
    submodule.add_to_index(false).expect("submodule indexes");
    submodule.add_finalize().expect("submodule finalizes");
    repo.index().expect("repo index opens").write().expect("repo index writes to disk");
    git(fixture.path(), &["commit", "-qm", "add submodule"]);

    write_file(&fixture.path().join("lib"), "lib.txt", "v2\n");
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, Some(head_oid.clone())),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    match error {
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::SubmoduleChanges { path },
            ..
        } => assert_eq!(path, "lib"),
        other => panic!("expected SubmoduleChanges, got {other:?}"),
    }
    assert_eq!(fixture.stash_count(), 0, "a submodule refusal must not stash anything first");
    assert_eq!(fixture.head_oid(), head_oid, "a submodule refusal must not move HEAD");
}

#[test]
fn switch_with_changes_refuses_an_ignored_blocker() {
    let fixture = Fixture::new();
    write_file(fixture.path(), ".gitignore", "blocked.txt\n");
    git(fixture.path(), &["add", ".gitignore"]);
    git(fixture.path(), &["commit", "-qm", "ignore blocked.txt"]);
    git(fixture.path(), &["branch", TARGET_BRANCH, MAIN_BRANCH]);
    git(fixture.path(), &["checkout", "-q", TARGET_BRANCH]);
    write_file(fixture.path(), "blocked.txt", "tracked on target\n");
    git(fixture.path(), &["add", "-f", "blocked.txt"]);
    git(fixture.path(), &["commit", "-qm", "track blocked.txt on target"]);
    git(fixture.path(), &["checkout", "-q", MAIN_BRANCH]);
    write_file(fixture.path(), "blocked.txt", "locally ignored\n");
    let head_oid = fixture.head_oid();

    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::Carry, false, Some(head_oid.clone())),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    match error {
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::IgnoredPathsInTheWay { paths },
            ..
        } => assert_eq!(paths, vec!["blocked.txt".to_owned()]),
        other => panic!("expected IgnoredPathsInTheWay, got {other:?}"),
    }
    assert_eq!(fixture.stash_count(), 0, "an ignored blocker must never be stashed");
    assert_eq!(fixture.head_oid(), head_oid, "an ignored blocker must not move HEAD");
}

#[test]
fn switch_with_changes_refuses_when_target_is_checked_out_elsewhere() {
    let fixture = Fixture::new();
    fixture.create_target_changing_readme();
    let linked = tempfile::tempdir().expect("linked worktree tempdir exists");
    std::fs::remove_dir(linked.path()).expect("placeholder directory is removable");
    git(
        fixture.path(),
        &["worktree", "add", "-q", linked.path().to_str().expect("UTF-8 path"), TARGET_BRANCH],
    );
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    let head_oid = fixture.head_oid();

    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndSwitch, false, Some(head_oid.clone())),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SwitchMutationRefused {
                reason: SwitchMutationRefusal::CheckedOutElsewhere { .. },
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(fixture.stash_count(), 0, "an occupied target must be refused before any stash");
    assert_eq!(fixture.head_oid(), head_oid, "an occupied target refusal must not move HEAD");
}

#[test]
fn switch_with_changes_preserves_partially_staged_content_across_a_return() {
    let fixture = Fixture::new();
    fixture.create_target_adding_file();
    let staged_body = "LOCAL-line1\nline2\nline3\nEXTRA\n";
    write_file(fixture.path(), README_FILE, LOCAL_README_BODY);
    git(fixture.path(), &["add", README_FILE]);
    write_file(fixture.path(), README_FILE, staged_body);
    let head_oid = fixture.head_oid();

    git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request(TARGET_BRANCH, SwitchChangesChoice::StashAndReturn, false, Some(head_oid)),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("stash and return switch succeeds");

    let returning = git_engine::checkout_resuming_switch(
        &fixture.path_argument(),
        &CheckoutRequest { target: MAIN_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("returning succeeds");
    let switch_return = returning.switch_return.expect("a pending return must be reported");
    assert_eq!(switch_return.status, SwitchReturnStatus::Applied);

    assert_eq!(
        fixture.read_readme(),
        staged_body,
        "the unstaged layer on top of the staged change must come back"
    );
    let staged_names = git(fixture.path(), &["diff", "--cached", "--name-only"]);
    assert_eq!(
        staged_names, README_FILE,
        "the readme must still be staged, not reinstated as a plain worktree change"
    );
}

#[test]
fn analyze_dirty_switch_reports_no_blockers_for_an_unchanged_target() {
    let fixture = Fixture::new();

    let analysis = git_engine::analyze_dirty_switch(
        &fixture.path_argument(),
        &DirtySwitchAnalysisRequest { target: MAIN_BRANCH.to_owned() },
    )
    .expect("analysis succeeds");

    assert!(analysis.is_none(), "switching to the current branch must report no blockers");
}
