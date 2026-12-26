#![cfg(unix)]

use std::path::Path;

use shared_errors::{Error, StashMutationRefusal, SwitchMutationRefusal};
use shared_types::{
    StashSaveRequest, SwitchChangesChoice, SwitchReturnStatus, SwitchWithChangesOutcome,
    SwitchWithChangesRequest,
};
use test_support::{git, write_file};

use crate::common::script_fixture;

const MAIN: &str = "main";
const TARGET: &str = "target";
const FILE: &str = "tracked.txt";
const NOTES: &str = "notes.txt";
const BLOCKING: &str = "blocking.txt";
const EXTRA: &str = "extra.txt";
const BASE: &str = "base\n";
const STAGED: &str = "staged\n";
const UNSTAGED: &str = "unstaged\n";
const LOCAL: &str = "local untracked\n";

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let fixture = Self(tempfile::tempdir().expect("temporary repository"));
        git(fixture.path(), &["init", "-q", "-b", MAIN]);
        git(fixture.path(), &["config", "user.name", "Test"]);
        git(fixture.path(), &["config", "user.email", "test@example.test"]);
        write_file(fixture.path(), FILE, BASE);
        write_file(fixture.path(), NOTES, BASE);
        git(fixture.path(), &["add", "."]);
        git(fixture.path(), &["commit", "-qm", "base"]);
        git(fixture.path(), &["checkout", "-qb", TARGET]);
        write_file(fixture.path(), FILE, "target\n");
        write_file(fixture.path(), BLOCKING, "target untracked path\n");
        git(fixture.path(), &["add", "."]);
        git(fixture.path(), &["commit", "-qm", "target"]);
        git(fixture.path(), &["checkout", "-q", MAIN]);
        fixture
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn switch(
        &self,
        target: &str,
        choice: SwitchChangesChoice,
        include_untracked: bool,
    ) -> Result<SwitchWithChangesOutcome, Error> {
        let branch = git(self.path(), &["symbolic-ref", "--short", "HEAD"]);
        self.switch_with_expected_branch(target, choice, include_untracked, Some(branch))
    }

    fn switch_with_expected_branch(
        &self,
        target: &str,
        choice: SwitchChangesChoice,
        include_untracked: bool,
        expected_branch: Option<String>,
    ) -> Result<SwitchWithChangesOutcome, Error> {
        git_engine::switch_with_changes(
            self.path().to_str().expect("UTF-8 repository"),
            &SwitchWithChangesRequest {
                target: target.to_owned(),
                choice,
                include_untracked,
                expected_head_oid: Some(git(self.path(), &["rev-parse", "HEAD"])),
                expected_branch,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
    }

    fn stashes(&self) -> Vec<shared_types::StashEntry> {
        git_engine::list_stashes(self.path().to_str().expect("UTF-8 repository"))
            .expect("stash listing")
            .entries
    }

    fn partial(&self) {
        write_file(self.path(), FILE, STAGED);
        git(self.path(), &["add", FILE]);
        write_file(self.path(), FILE, UNSTAGED);
    }

    fn assert_partial(&self) {
        assert_eq!(git(self.path(), &["show", ":tracked.txt"]), STAGED.trim());
        assert_eq!(
            std::fs::read_to_string(self.path().join(FILE)).expect("worktree file"),
            UNSTAGED
        );
    }
}

#[test]
fn return_preserves_index_worktree_and_all_untracked_files_despite_a_decoy_stash() {
    let fixture = Fixture::new();
    fixture.partial();
    write_file(fixture.path(), BLOCKING, LOCAL);
    write_file(fixture.path(), EXTRA, LOCAL);
    let before = git(fixture.path(), &["status", "--porcelain"]);
    let refusal = fixture.switch(TARGET, SwitchChangesChoice::StashAndReturn, false).unwrap_err();
    assert!(matches!(refusal, Error::SwitchMutationRefused {
        reason: SwitchMutationRefusal::UntrackedConsentRequired { ref paths }, ..
    } if paths == &[BLOCKING.to_owned()]));
    assert_eq!(git(fixture.path(), &["status", "--porcelain"]), before);
    assert_eq!(fixture.stashes().len(), 0);

    let saved = fixture
        .switch(TARGET, SwitchChangesChoice::StashAndReturn, true)
        .expect("stash and switch")
        .stash
        .expect("saved stash");
    assert_eq!(saved.message, "On main: gitvane-switch-return: main: main");
    assert!(!fixture.path().join(EXTRA).exists());
    write_file(fixture.path(), NOTES, "decoy\n");
    git(fixture.path(), &["stash", "push", "-qm", "decoy"]);
    let entries = fixture.stashes();
    assert_eq!(entries.len(), 2);
    let decoy = entries[0].oid.clone();
    assert_ne!(decoy, saved.oid);
    write_file(fixture.path(), "unrelated.txt", LOCAL);

    let returning = fixture
        .switch(MAIN, SwitchChangesChoice::Unspecified, false)
        .expect("return")
        .switch_return
        .expect("return outcome");
    assert_eq!(returning.stash_oid, saved.oid);
    assert_eq!(returning.status, SwitchReturnStatus::Applied);
    fixture.assert_partial();
    for path in [BLOCKING, EXTRA, "unrelated.txt"] {
        assert_eq!(
            std::fs::read_to_string(fixture.path().join(path)).expect("untracked restored"),
            LOCAL
        );
    }
    let remaining = fixture.stashes();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].oid, decoy);
}

#[test]
fn return_stash_conflicts_name_the_kept_stash_and_paths() {
    for local_changes in [true, false] {
        let fixture = Fixture::new();
        git(fixture.path(), &["branch", "same-tree"]);
        write_file(fixture.path(), FILE, "stashed\n");
        let stash = fixture
            .switch("same-tree", SwitchChangesChoice::StashAndReturn, false)
            .expect("switch away")
            .stash
            .expect("return stash");
        if local_changes {
            write_file(fixture.path(), FILE, UNSTAGED);
        } else {
            git(fixture.path(), &["checkout", "-q", MAIN]);
            write_file(fixture.path(), FILE, "committed since stash\n");
            git(fixture.path(), &["commit", "-qam", "change return branch"]);
            git(fixture.path(), &["checkout", "-q", "same-tree"]);
        }
        let outcome = fixture
            .switch(MAIN, SwitchChangesChoice::Unspecified, false)
            .expect("switch succeeds despite restore conflict");
        assert_eq!(outcome.checkout.branch_name.as_deref(), Some(MAIN));
        let returned = outcome.switch_return.expect("return outcome");
        assert_eq!(returned.status, SwitchReturnStatus::Kept);
        assert_eq!(returned.stash_oid, stash.oid);
        let detail = returned.detail.expect("restore detail");
        assert!(detail.contains(&stash.oid[..8]), "{detail}");
        assert!(detail.contains(FILE), "{detail}");
        assert_eq!(outcome.post_checkout_warning, None);
        let remaining = fixture.stashes();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].oid, stash.oid);
        if local_changes {
            assert_eq!(std::fs::read_to_string(fixture.path().join(FILE)).unwrap(), UNSTAGED);
            assert_eq!(git(fixture.path(), &["diff", "--name-only", "--diff-filter=U"]), "");
        } else {
            assert_eq!(git(fixture.path(), &["diff", "--name-only", "--diff-filter=U"]), FILE);
        }
    }
}

#[test]
fn failed_post_checkout_hook_reports_success_and_keeps_the_identified_stash() {
    let fixture = Fixture::new();
    fixture.partial();
    let hooks = fixture.path().join(".git/hooks");
    std::fs::create_dir_all(&hooks).expect("hook directory");
    git(fixture.path(), &["config", "core.hooksPath", hooks.to_str().expect("UTF-8 hooks")]);
    script_fixture::write_executable(&hooks.join("post-checkout"), "#!/bin/sh\nexit 1\n");
    let outcome = fixture
        .switch(TARGET, SwitchChangesChoice::StashAndSwitch, false)
        .expect("checkout succeeds despite hook");
    assert_eq!(outcome.checkout.branch_name.as_deref(), Some(TARGET));
    assert!(outcome.post_checkout_warning.is_some());
    let stash = outcome.stash.expect("stash identity survives hook failure");
    let entries = fixture.stashes();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].oid, stash.oid);
    assert_eq!(git(fixture.path(), &["status", "--porcelain"]), "");
}

#[test]
fn failed_checkout_puts_staged_and_unstaged_changes_back_and_names_the_stash() {
    let fixture = Fixture::new();
    git(fixture.path(), &["branch", "same-tree"]);
    fixture.partial();
    std::fs::write(fixture.path().join(".git/HEAD.lock"), "locked").expect("hold HEAD lock");
    let error =
        fixture.switch("same-tree", SwitchChangesChoice::StashAndSwitch, false).unwrap_err();
    match error {
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::StashOperationFailed { stash_oid, detail },
            ..
        } => {
            assert_eq!(
                git(fixture.path(), &["show", &format!("{stash_oid}:tracked.txt")]),
                UNSTAGED.trim()
            );
            assert_eq!(
                git(fixture.path(), &["show", &format!("{stash_oid}^2:tracked.txt")]),
                STAGED.trim()
            );
            assert!(detail.contains(&stash_oid), "{detail}");
            assert!(detail.contains("changes were put back"), "{detail}");
        }
        other => panic!("expected identified stash recovery, got {other:?}"),
    }
    fixture.assert_partial();
    assert_eq!(git(fixture.path(), &["branch", "--show-current"]), MAIN);
    assert_eq!(fixture.stashes().len(), 0);
}

#[test]
fn explicit_stash_modes_stash_tracked_changes_without_blockers_but_leave_unrelated_untracked() {
    for (target, choice) in [
        (TARGET, SwitchChangesChoice::StashAndSwitch),
        (TARGET, SwitchChangesChoice::StashAndReturn),
        (MAIN, SwitchChangesChoice::StashAndReturn),
    ] {
        let fixture = Fixture::new();
        write_file(fixture.path(), NOTES, STAGED);
        git(fixture.path(), &["add", NOTES]);
        write_file(fixture.path(), NOTES, UNSTAGED);
        write_file(fixture.path(), EXTRA, LOCAL);
        let outcome = fixture.switch(target, choice, true).expect("nonblocking changes stashed");
        let stash = outcome.stash.expect("explicit stash must not silently carry");
        assert_eq!(std::fs::read_to_string(fixture.path().join(NOTES)).expect("notes"), BASE);
        assert_eq!(
            std::fs::read_to_string(fixture.path().join(EXTRA)).expect("unrelated untracked"),
            LOCAL
        );
        assert_eq!(git(fixture.path(), &["diff", "--cached", "--name-only"]), "");
        let entries = fixture.stashes();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].oid, stash.oid);
    }
}

#[test]
fn ignored_file_is_refused_before_any_mutation_with_or_without_a_choice() {
    for choice in [SwitchChangesChoice::Unspecified, SwitchChangesChoice::StashAndSwitch] {
        let fixture = Fixture::new();
        write_file(fixture.path(), ".git/info/exclude", "blocking.txt\n");
        write_file(fixture.path(), BLOCKING, LOCAL);
        fixture.partial();
        let before = git(fixture.path(), &["status", "--porcelain", "--ignored"]);
        let error = fixture.switch(TARGET, choice, true).unwrap_err();
        assert!(matches!(error, Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::FilesInTheWay { ref ignored, .. }, ..
        } if ignored == &[BLOCKING.to_owned()]));
        assert_eq!(git(fixture.path(), &["status", "--porcelain", "--ignored"]), before);
        assert_eq!(git(fixture.path(), &["branch", "--show-current"]), MAIN);
        assert_eq!(fixture.stashes().len(), 0);
        assert_eq!(
            std::fs::read_to_string(fixture.path().join(BLOCKING)).expect("ignored file"),
            LOCAL
        );
    }
}

#[test]
fn recreated_branch_with_unrelated_history_keeps_the_return_stash() {
    let fixture = Fixture::new();
    fixture.partial();
    let stash = fixture
        .switch(TARGET, SwitchChangesChoice::StashAndReturn, false)
        .expect("switch away")
        .stash
        .expect("return stash");
    git(fixture.path(), &["checkout", "-q", "--orphan", "unrelated"]);
    git(fixture.path(), &["commit", "-qm", "unrelated root"]);
    git(fixture.path(), &["branch", "-f", MAIN, "HEAD"]);
    git(fixture.path(), &["checkout", "-q", TARGET]);
    let outcome = fixture
        .switch(MAIN, SwitchChangesChoice::Unspecified, false)
        .expect("checkout recreated branch");
    let returned = outcome.switch_return.expect("unrelated stash identified");
    assert_eq!(returned.stash_oid, stash.oid);
    assert_eq!(returned.status, SwitchReturnStatus::Kept);
    assert_eq!(git(fixture.path(), &["status", "--porcelain"]), "");
    let remaining = fixture.stashes();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].oid, stash.oid);
}

#[test]
fn carry_merges_separate_changes_in_the_same_file_and_restores_the_index() {
    const ORIGINAL: &str = "first\nsecond\nthird\nfourth\nfifth\nsixth\nlast\n";
    const TARGET_TEXT: &str = "target\nsecond\nthird\nfourth\nfifth\nsixth\nlast\n";
    const STAGED_TEXT: &str = "first\nsecond\nthird\nfourth\nfifth\nsixth\nstaged\n";
    const LOCAL_TEXT: &str = "first\nsecond\nthird\nfourth\nfifth\nsixth\nlocal\n";
    const MERGED_INDEX: &str = "target\nsecond\nthird\nfourth\nfifth\nsixth\nstaged";
    const MERGED_WORKTREE: &str = "target\nsecond\nthird\nfourth\nfifth\nsixth\nlocal\n";
    let fixture = Fixture::new();
    write_file(fixture.path(), FILE, ORIGINAL);
    git(fixture.path(), &["commit", "-qam", "multiline base"]);
    git(fixture.path(), &["checkout", "-qB", TARGET]);
    write_file(fixture.path(), FILE, TARGET_TEXT);
    git(fixture.path(), &["commit", "-qam", "target first line"]);
    git(fixture.path(), &["checkout", "-q", MAIN]);
    write_file(fixture.path(), FILE, STAGED_TEXT);
    git(fixture.path(), &["add", FILE]);
    write_file(fixture.path(), FILE, LOCAL_TEXT);
    let index = std::fs::read(fixture.path().join(".git/index")).unwrap();
    let error = fixture.switch(TARGET, SwitchChangesChoice::Unspecified, false).unwrap_err();
    assert!(matches!(
        error,
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::FilesInTheWay { carry_available: true, .. },
            ..
        }
    ));
    assert_eq!(std::fs::read(fixture.path().join(".git/index")).unwrap(), index);
    let outcome = fixture.switch(TARGET, SwitchChangesChoice::Carry, false).expect("carry");
    assert_eq!(outcome.checkout.branch_name.as_deref(), Some(TARGET));
    let stash = outcome.stash.expect("carry stash");
    let restored = outcome.switch_return.expect("carry restore");
    assert_eq!(restored.stash_oid, stash.oid);
    assert_eq!(restored.status, SwitchReturnStatus::Applied);
    assert_eq!(git(fixture.path(), &["show", ":tracked.txt"]), MERGED_INDEX);
    assert_eq!(std::fs::read_to_string(fixture.path().join(FILE)).unwrap(), MERGED_WORKTREE);
    assert_eq!(fixture.stashes().len(), 0);
}

#[test]
fn carry_refuses_a_real_conflict_without_changing_the_repository() {
    let fixture = Fixture::new();
    fixture.partial();
    let head = git(fixture.path(), &["rev-parse", "HEAD"]);
    let before = git(fixture.path(), &["status", "--porcelain"]);
    let index = std::fs::read(fixture.path().join(".git/index")).unwrap();
    let error = fixture.switch(TARGET, SwitchChangesChoice::Carry, false).unwrap_err();
    assert!(matches!(
        error,
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::FilesInTheWay { carry_available: false, .. },
            ..
        }
    ));
    assert_eq!(std::fs::read(fixture.path().join(".git/index")).unwrap(), index);
    assert_eq!(git(fixture.path(), &["rev-parse", "HEAD"]), head);
    assert_eq!(git(fixture.path(), &["branch", "--show-current"]), MAIN);
    assert_eq!(git(fixture.path(), &["status", "--porcelain"]), before);
    fixture.assert_partial();
    assert_eq!(fixture.stashes().len(), 0);
}

#[test]
fn carry_refuses_when_only_the_staged_version_conflicts() {
    const ORIGINAL: &str = "first\nsecond\nthird\nfourth\nfifth\nlast\n";
    let fixture = Fixture::new();
    write_file(fixture.path(), FILE, ORIGINAL);
    git(fixture.path(), &["commit", "-qam", "multiline base"]);
    git(fixture.path(), &["checkout", "-qB", TARGET]);
    write_file(fixture.path(), FILE, ORIGINAL.replace("first", "target"));
    git(fixture.path(), &["commit", "-qam", "target first line"]);
    git(fixture.path(), &["checkout", "-q", MAIN]);
    write_file(fixture.path(), FILE, ORIGINAL.replace("first", "staged"));
    git(fixture.path(), &["add", FILE]);
    write_file(fixture.path(), FILE, ORIGINAL.replace("last", "local"));
    let error = fixture.switch(TARGET, SwitchChangesChoice::Carry, false).unwrap_err();
    assert!(matches!(
        error,
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::FilesInTheWay { carry_available: false, .. },
            ..
        }
    ));
    assert_eq!(git(fixture.path(), &["branch", "--show-current"]), MAIN);
    assert_eq!(fixture.stashes().len(), 0);
}

#[test]
fn linked_worktree_does_not_take_the_main_worktrees_return_stash() {
    let fixture = Fixture::new();
    fixture.partial();
    let stash = fixture
        .switch(TARGET, SwitchChangesChoice::StashAndReturn, false)
        .expect("switch away")
        .stash
        .expect("return stash");
    git(fixture.path(), &["checkout", "-q", "--detach"]);
    let linked = fixture.path().join("linked");
    let path = linked.to_str().expect("UTF-8 linked worktree");
    git(fixture.path(), &["worktree", "add", "-q", "-b", "linked-start", path, TARGET]);
    let outcome = git_engine::switch_with_changes(
        path,
        &SwitchWithChangesRequest {
            target: MAIN.to_owned(),
            choice: SwitchChangesChoice::Unspecified,
            include_untracked: false,
            expected_head_oid: Some(git(&linked, &["rev-parse", "HEAD"])),
            expected_branch: Some("linked-start".to_owned()),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("switch linked worktree");
    assert!(outcome.switch_return.is_none());
    assert_eq!(std::fs::read_to_string(linked.join(FILE)).unwrap(), BASE);
    assert_eq!(git(&linked, &["status", "--porcelain"]), "");
    let remaining = fixture.stashes();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].oid, stash.oid);
}

#[test]
fn a_branch_created_at_the_same_commit_refuses_a_return_stash_as_stale() {
    let fixture = Fixture::new();
    git(fixture.path(), &["checkout", "-qb", "tmp"]);
    let error = fixture
        .switch_with_expected_branch(
            TARGET,
            SwitchChangesChoice::StashAndReturn,
            false,
            Some(MAIN.to_owned()),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        Error::SwitchMutationRefused { reason: SwitchMutationRefusal::StaleHead, .. }
    ));
    assert_eq!(fixture.stashes().len(), 0);
    assert_eq!(git(fixture.path(), &["branch", "--show-current"]), "tmp");
}

#[test]
fn a_stale_head_refusal_reports_the_current_commit_and_branch() {
    let fixture = Fixture::new();
    let head = git(fixture.path(), &["rev-parse", "HEAD"]);
    git(fixture.path(), &["commit", "--quiet", "--allow-empty", "-m", "moved"]);
    let moved = git(fixture.path(), &["rev-parse", "HEAD"]);
    let error = git_engine::switch_with_changes(
        fixture.path().to_str().expect("UTF-8 repository"),
        &SwitchWithChangesRequest {
            target: TARGET.to_owned(),
            choice: SwitchChangesChoice::Unspecified,
            include_untracked: false,
            expected_head_oid: Some(head),
            expected_branch: Some(MAIN.to_owned()),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    match error {
        Error::SwitchMutationRefused {
            reason: SwitchMutationRefusal::StaleHead, context, ..
        } => {
            assert_eq!(context.target, TARGET);
            assert_eq!(context.head_oid, Some(moved));
            assert_eq!(context.head_branch, Some(MAIN.to_owned()));
        }
        other => panic!("expected a stale head refusal, got {other:?}"),
    }
}

#[test]
fn a_blocked_merge_uses_the_switch_choices_and_restores_a_failed_attempt() {
    let fixture = Fixture::new();
    fixture.partial();
    let path = fixture.path().to_str().unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let policy = git_engine::StructuralPolicy::Disabled;
    let error =
        git_engine::start_merge(path, TARGET, false, None, environment, policy).unwrap_err();
    let Error::SwitchMutationRefused {
        context,
        reason: SwitchMutationRefusal::FilesInTheWay { tracked, carry_available, .. },
        ..
    } = error
    else {
        panic!("expected local changes dialog");
    };
    assert_eq!(tracked, [FILE.to_owned()]);
    assert!(!carry_available);
    fixture.assert_partial();
    assert_eq!(fixture.stashes().len(), 0);
    let request = SwitchWithChangesRequest {
        target: context.target,
        choice: SwitchChangesChoice::StashAndSwitch,
        include_untracked: false,
        expected_head_oid: context.head_oid,
        expected_branch: context.head_branch,
    };
    let original =
        git_engine::start_merge(path, "missing-branch", false, None, environment, policy)
            .unwrap_err();
    let failed = git_engine::with_integration_changes(
        path,
        &request,
        git_engine::IntegrationChangesMode::Merge { no_ff: false },
        environment,
        || git_engine::start_merge(path, "missing-branch", false, None, environment, policy),
        |outcome| {
            matches!(
                outcome.status,
                shared_types::MergeStatus::Merged | shared_types::MergeStatus::UpToDate
            )
        },
    );
    let failed = failed.unwrap_err();
    assert_eq!(std::mem::discriminant(&failed), std::mem::discriminant(&original));
    assert_eq!(failed.to_string(), original.to_string());
    fixture.assert_partial();
    assert_eq!(fixture.stashes().len(), 0);
    let (merged, changes) = git_engine::with_integration_changes(
        path,
        &request,
        git_engine::IntegrationChangesMode::Merge { no_ff: false },
        environment,
        || git_engine::start_merge(path, &request.target, false, None, environment, policy),
        |outcome| {
            matches!(
                outcome.status,
                shared_types::MergeStatus::Merged | shared_types::MergeStatus::UpToDate
            )
        },
    )
    .unwrap();
    assert!(matches!(merged.status, shared_types::MergeStatus::Merged));
    assert_eq!(changes.unwrap().status, SwitchReturnStatus::Kept);
    assert_eq!(git(fixture.path(), &["rev-parse", "HEAD"]), request.target);
    assert_eq!(fixture.stashes().len(), 1);
}

#[test]
fn merging_unrelated_history_with_local_changes_reports_the_merge_refusal() {
    let fixture = Fixture::new();
    fixture.partial();
    let tree = git(fixture.path(), &["rev-parse", "HEAD^{tree}"]);
    let unrelated = git(fixture.path(), &["commit-tree", &tree, "-m", "unrelated"]);
    let error = git_engine::start_merge(
        fixture.path().to_str().unwrap(),
        &unrelated,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )
    .unwrap_err();
    assert!(!matches!(error, Error::SwitchMutationRefused { .. }), "{error:?}");
    fixture.assert_partial();
}

#[test]
fn a_conflicted_merge_keeps_the_stash_and_returns_the_conflict_outcome() {
    let fixture = Fixture::new();
    write_file(fixture.path(), FILE, "main change\n");
    git(fixture.path(), &["add", FILE]);
    git(fixture.path(), &["commit", "-qm", "main diverges"]);
    fixture.partial();
    let request = SwitchWithChangesRequest {
        target: git(fixture.path(), &["rev-parse", TARGET]),
        choice: SwitchChangesChoice::StashAndSwitch,
        include_untracked: false,
        expected_head_oid: Some(git(fixture.path(), &["rev-parse", "HEAD"])),
        expected_branch: Some(MAIN.to_owned()),
    };
    let path = fixture.path().to_str().unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let (outcome, changes) = git_engine::with_integration_changes(
        path,
        &request,
        git_engine::IntegrationChangesMode::Merge { no_ff: false },
        environment,
        || {
            git_engine::start_merge(
                path,
                &request.target,
                false,
                None,
                environment,
                git_engine::StructuralPolicy::Disabled,
            )
        },
        |outcome| {
            matches!(
                outcome.status,
                shared_types::MergeStatus::Merged | shared_types::MergeStatus::UpToDate
            )
        },
    )
    .unwrap();
    assert!(matches!(outcome.status, shared_types::MergeStatus::Conflicted));
    let changes = changes.unwrap();
    assert_eq!(changes.status, SwitchReturnStatus::Kept);
    let stashes = fixture.stashes();
    assert_eq!(stashes.len(), 1);
    assert_eq!(stashes[0].oid, changes.stash_oid);
    assert_eq!(git(fixture.path(), &["show", "stash:tracked.txt"]), UNSTAGED.trim());
    assert_eq!(git(fixture.path(), &["show", "stash^2:tracked.txt"]), STAGED.trim());
    assert_eq!(
        git2::Repository::open(fixture.path()).unwrap().state(),
        git2::RepositoryState::Merge
    );
}

#[test]
fn a_plain_merge_keeps_unrelated_local_changes() {
    for no_ff in [false, true] {
        let fixture = Fixture::new();
        write_file(fixture.path(), NOTES, "main committed notes\n");
        git(fixture.path(), &["add", NOTES]);
        git(fixture.path(), &["commit", "-qm", "main notes"]);
        write_file(fixture.path(), NOTES, "local notes\n");
        let outcome = git_engine::start_merge(
            fixture.path().to_str().unwrap(),
            TARGET,
            no_ff,
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Disabled,
        )
        .unwrap();
        assert!(matches!(outcome.status, shared_types::MergeStatus::Merged));
        assert_eq!(std::fs::read_to_string(fixture.path().join(NOTES)).unwrap(), "local notes\n");
        assert_eq!(git(fixture.path(), &["diff", "--name-only"]), NOTES);
        assert_eq!(fixture.stashes().len(), 0);
    }
}

#[test]
fn a_file_left_out_by_the_sparse_patterns_is_not_a_deleted_file() {
    let fixture = Fixture::new();
    let root = fixture.path();
    let left_out = root.join(NOTES);
    git(root, &["config", "core.sparseCheckout", "true"]);
    write_file(root, ".git/info/sparse-checkout", format!("/*\n!/{NOTES}\n"));
    git(root, &["update-index", "--skip-worktree", NOTES]);
    std::fs::remove_file(&left_out).expect("leave the file out");
    let path = root.to_str().expect("UTF-8 repository");

    assert!(!git_engine::has_tracked_changes(path).expect("clean check"));
    let stash = git_engine::save_stash(
        path,
        &StashSaveRequest {
            message: None,
            include_untracked: false,
            keep_index: false,
            paths: Vec::new(),
        },
    );
    assert!(
        matches!(
            stash,
            Err(Error::StashMutationRefused { reason: StashMutationRefusal::NoLocalChanges, .. })
        ),
        "{stash:?}"
    );
    fixture.switch(TARGET, SwitchChangesChoice::Unspecified, false).expect("a clean switch");

    assert!(!left_out.exists());
    assert_eq!(std::fs::read_to_string(root.join(FILE)).expect("switched file"), "target\n");
}
