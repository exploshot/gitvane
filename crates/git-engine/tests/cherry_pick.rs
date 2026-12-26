use std::path::Path;

use test_support::write_and_stage as stage;

use crate::common;

use common::{
    bare_remote::{BareRemoteFixture, DIRTY_CONTENT, MAIN_REF, TRACKED_FILE},
    commit_all, test_signature,
};
use git_engine::{
    GitEnvironmentPolicy, OpenSequence, StructuralPolicy, abort_cherry_pick, cherry_pick_commits,
    cherry_pick_in_progress, continue_cherry_pick, forget_sequence, get_merge_conflicts,
    in_progress_operations, resolve_merge_conflicts, skip_cherry_pick, start_merge,
};
use git2::{FileMode, Oid, Repository, RepositoryState, build::CheckoutBuilder};
use shared_errors::Error;
use shared_types::{CherryPickOutcome, ConflictResolution, ConflictResolutionChoice};

const ENVIRONMENT: GitEnvironmentPolicy = GitEnvironmentPolicy::ScrubInherited;
const SOURCE_BRANCH: &str = "source";
const SOURCE_REF: &str = "refs/heads/source";
const FILE_A: &str = "alpha.txt";
const FILE_B: &str = "beta.txt";
const FILE_LOCAL: &str = "local.txt";
const CONTENT_A: &str = "alpha\n";
const CONTENT_B: &str = "beta\n";
const OURS: &str = "current branch\n";
const THEIRS: &str = "source branch\n";
const USER_NAME: &str = "Cherry Pick Committer";
const USER_EMAIL: &str = "cherry-pick@example.test";
const MESSAGE_A: &str = "Add alpha\n\nPreserve the original message.\n";
const MESSAGE_B: &str = "Add beta\n";
const MESSAGE_CONFLICT: &str = "Change tracked file\n";
const MESSAGE_LOCAL: &str = "Advance current branch\n";
const FIRST_PARENT: usize = 0;

fn fixture(name: &str) -> BareRemoteFixture {
    let fixture = BareRemoteFixture::new(name);
    let mut config = fixture.local.config().unwrap();
    config.set_str("user.name", USER_NAME).unwrap();
    config.set_str("user.email", USER_EMAIL).unwrap();
    config.set_bool("commit.gpgSign", false).unwrap();
    drop(config);
    fixture
}

fn path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn head(repo: &Repository) -> Oid {
    repo.head().unwrap().peel_to_commit().unwrap().id()
}

fn advance(repo: &Repository, file: &str, content: &str, message: &str) -> Oid {
    stage(repo, file, content);
    commit_all(repo, message, Some(head(repo)))
}

fn checkout(repo: &Repository, reference: &str) {
    let object = repo.revparse_single(reference).unwrap();
    repo.checkout_tree(&object, Some(CheckoutBuilder::new().force())).unwrap();
    repo.set_head(reference).unwrap();
}

fn start_source(repo: &Repository) {
    repo.branch(SOURCE_BRANCH, &repo.find_commit(head(repo)).unwrap(), false).unwrap();
    checkout(repo, SOURCE_REF);
}

fn clean_sequence(fixture: &BareRemoteFixture) -> (Oid, Oid, Oid) {
    let repo = &fixture.local;
    start_source(repo);
    let first = advance(repo, FILE_A, CONTENT_A, MESSAGE_A);
    let second = advance(repo, FILE_B, CONTENT_B, MESSAGE_B);
    checkout(repo, MAIN_REF);
    let original = advance(repo, FILE_LOCAL, OURS, MESSAGE_LOCAL);
    (original, first, second)
}

fn conflicting_sequence(fixture: &BareRemoteFixture) -> (Oid, Oid, Oid, Oid) {
    let repo = &fixture.local;
    start_source(repo);
    let first = advance(repo, FILE_A, CONTENT_A, MESSAGE_A);
    let conflict = advance(repo, TRACKED_FILE, THEIRS, MESSAGE_CONFLICT);
    let last = advance(repo, FILE_B, CONTENT_B, MESSAGE_B);
    checkout(repo, MAIN_REF);
    let original = advance(repo, TRACKED_FILE, OURS, MESSAGE_LOCAL);
    (original, first, conflict, last)
}

fn assert_no_operation(fixture: &BareRemoteFixture) {
    let repo = &fixture.local;
    assert!(!repo.head().unwrap().peel_to_tree().unwrap().is_empty());
    let index = repo.index().unwrap();
    assert!(!index.is_empty());
    assert!(!index.has_conflicts());
    assert_eq!(repo.state(), RepositoryState::Clean);
    assert!(!cherry_pick_in_progress(path(fixture)).unwrap());
}

fn assert_conflicted(result: Result<CherryPickOutcome, Error>) {
    let outcome = result.unwrap();
    assert!(outcome.conflict.as_ref().is_some_and(|detail| !detail.is_empty()), "{outcome:?}");
}

fn assert_paused(fixture: &BareRemoteFixture) {
    assert!(cherry_pick_in_progress(path(fixture)).unwrap());
    let conflicts = get_merge_conflicts(path(fixture)).unwrap();
    assert!(!conflicts.is_empty());
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].path, TRACKED_FILE);
}

#[test]
fn clean_pick_preserves_author_message_and_advances_current_head() {
    let fixture = fixture("cherry-pick-clean");
    let (original, first, _) = clean_sequence(&fixture);
    let source = fixture.local.find_commit(first).unwrap();

    let outcome = cherry_pick_commits(path(&fixture), &[first.to_string()], ENVIRONMENT).unwrap();

    let commit = fixture.local.head().unwrap().peel_to_commit().unwrap();
    assert!(outcome.conflict.is_none());
    assert_eq!(commit.id().to_string(), outcome.commit.commit_oid);
    assert_eq!(commit.parent_id(FIRST_PARENT).unwrap(), original);
    assert_eq!(commit.author().name_bytes(), source.author().name_bytes());
    assert_eq!(commit.author().email_bytes(), source.author().email_bytes());
    assert_eq!(commit.author().when().seconds(), source.author().when().seconds());
    assert_eq!(commit.author().when().offset_minutes(), source.author().when().offset_minutes());
    assert_eq!(commit.message_bytes(), source.message_bytes());
    assert_eq!(commit.committer().name().unwrap(), USER_NAME);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(FILE_A)).unwrap(),
        CONTENT_A
    );
    assert_no_operation(&fixture);
}

#[test]
fn conflict_resolves_through_existing_surface_and_continues_remaining_picks() {
    let fixture = fixture("cherry-pick-continue");
    let (original, first, conflict, last) = conflicting_sequence(&fixture);
    let result = cherry_pick_commits(
        path(&fixture),
        &[first.to_string(), conflict.to_string(), last.to_string()],
        ENVIRONMENT,
    );
    assert_conflicted(result);
    assert_paused(&fixture);
    let applied = head(&fixture.local);
    assert_ne!(applied, original);
    assert_conflicted(continue_cherry_pick(path(&fixture), ENVIRONMENT));
    assert_eq!(head(&fixture.local), applied);
    assert_paused(&fixture);
    resolve_merge_conflicts(
        path(&fixture),
        &[ConflictResolution {
            workdir_oid: git_engine::get_merge_conflicts(path(&fixture)).unwrap()[0]
                .workdir_oid
                .clone(),
            path: TRACKED_FILE.to_owned(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    )
    .unwrap();

    let outcome = continue_cherry_pick(path(&fixture), ENVIRONMENT).unwrap();

    let final_commit = fixture.local.head().unwrap().peel_to_commit().unwrap();
    let resolution = final_commit.parent(FIRST_PARENT).unwrap();
    assert_eq!(resolution.parent_id(FIRST_PARENT).unwrap(), applied);
    assert_eq!(
        resolution.message_bytes(),
        fixture.local.find_commit(conflict).unwrap().message_bytes()
    );
    assert!(outcome.conflict.is_none());
    assert_eq!(final_commit.id().to_string(), outcome.commit.commit_oid);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        THEIRS
    );
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(FILE_B)).unwrap(),
        CONTENT_B
    );
    assert_no_operation(&fixture);
}

fn left_over_sequence(fixture: &BareRemoteFixture, content: &str) -> Repository {
    let (_, first, conflict, last) = conflicting_sequence(fixture);
    let picks = [first.to_string(), conflict.to_string(), last.to_string()];
    assert_conflicted(cherry_pick_commits(path(fixture), &picks, ENVIRONMENT));
    let repo = Repository::open(path(fixture)).unwrap();
    stage(&repo, TRACKED_FILE, content);
    std::fs::remove_file(repo.path().join("CHERRY_PICK_HEAD")).unwrap();
    assert_eq!(repo.state(), RepositoryState::Clean);
    assert!(cherry_pick_in_progress(path(fixture)).unwrap());
    repo
}

fn open_sequence(fixture: &BareRemoteFixture) -> Option<OpenSequence> {
    in_progress_operations(path(fixture)).unwrap().open_sequence
}

#[test]
fn a_sequence_given_up_with_a_reset_is_forgotten_without_losing_picks_or_staged_work() {
    let fixture = fixture("cherry-pick-forget");
    let (_, first, conflict, last) = conflicting_sequence(&fixture);
    let picks = [first.to_string(), conflict.to_string(), last.to_string()];
    assert_conflicted(cherry_pick_commits(path(&fixture), &picks, ENVIRONMENT));
    let applied = head(&fixture.local);
    let reset =
        test_support::git_command(path(&fixture)).args(["reset", "--hard"]).output().unwrap();
    assert!(reset.status.success(), "{reset:?}");
    assert_eq!(open_sequence(&fixture), Some(OpenSequence::AbortDiscards));
    let repo = Repository::open(path(&fixture)).unwrap();
    stage(&repo, FILE_LOCAL, OURS);
    let skipped = skip_cherry_pick(path(&fixture), ENVIRONMENT);
    assert!(matches!(skipped, Err(Error::Validation { .. })));
    std::fs::remove_file(repo.path().join("sequencer/head")).unwrap();
    assert_eq!(open_sequence(&fixture), Some(OpenSequence::StartMissing));

    let outcome = forget_sequence(path(&fixture), ENVIRONMENT).unwrap();

    assert_eq!(outcome.commit_oid, applied.to_string());
    assert_eq!(open_sequence(&fixture), None);
    let index = Repository::open(path(&fixture)).unwrap().index().unwrap();
    assert!(index.get_path(Path::new(FILE_LOCAL), 0).is_some());
    start_merge(path(&fixture), MAIN_REF, false, None, ENVIRONMENT, StructuralPolicy::Disabled)
        .unwrap();
    assert_no_operation(&fixture);
}

#[cfg(unix)]
#[test]
fn failed_quit_preserves_its_diagnostic_without_continue_or_abort_advice() {
    use std::os::unix::fs::PermissionsExt;

    const UNWRITABLE_DIRECTORY_MODE: u32 = 0o555;
    const WRITABLE_DIRECTORY_MODE: u32 = 0o755;

    let fixture = fixture("cherry-pick-quit-refused");
    let (_, first, conflict, last) = conflicting_sequence(&fixture);
    let picks = [first.to_string(), conflict.to_string(), last.to_string()];
    assert_conflicted(cherry_pick_commits(path(&fixture), &picks, ENVIRONMENT));
    let repo = Repository::open(path(&fixture)).unwrap();
    std::fs::remove_file(repo.path().join("CHERRY_PICK_HEAD")).unwrap();
    assert_eq!(repo.state(), RepositoryState::Clean);
    assert!(repo.index().unwrap().has_conflicts());
    let before = head(&repo);
    let index = std::fs::read(repo.path().join("index")).unwrap();
    let todo = std::fs::read(repo.path().join("sequencer/todo")).unwrap();
    let sequencer_directory = repo.path().join("sequencer");
    std::fs::set_permissions(
        &sequencer_directory,
        std::fs::Permissions::from_mode(UNWRITABLE_DIRECTORY_MODE),
    )
    .unwrap();

    let error = forget_sequence(path(&fixture), ENVIRONMENT).unwrap_err();

    std::fs::set_permissions(
        &sequencer_directory,
        std::fs::Permissions::from_mode(WRITABLE_DIRECTORY_MODE),
    )
    .unwrap();
    let Error::Repo { operation, path: failed_path, detail } = error else {
        panic!("expected a permission-denied removal failure, got {error:?}");
    };
    assert_eq!(operation, "operation_state");
    assert_eq!(failed_path, Some(sequencer_directory));
    assert!(detail.contains("Permission denied"), "{detail}");
    assert!(!detail.contains("retry continue or abort"), "{detail}");
    assert!(!detail.contains("blocking paths"), "{detail}");
    assert_eq!(head(&repo), before);
    assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), index);
    assert_eq!(std::fs::read(repo.path().join("sequencer/todo")).unwrap(), todo);
}

#[test]
fn a_left_over_sequence_never_takes_over_a_merge() {
    let fixture = fixture("cherry-pick-left-over-merge");
    let repo = left_over_sequence(&fixture, OURS);
    let before = head(&repo);
    let policy = StructuralPolicy::Disabled;
    let refused = start_merge(path(&fixture), SOURCE_BRANCH, false, None, ENVIRONMENT, policy);
    assert!(matches!(refused, Err(Error::Validation { .. })));
    let merge_head = repo.path().join("MERGE_HEAD");
    std::fs::write(&merge_head, format!("{}\n", repo.refname_to_id(SOURCE_REF).unwrap())).unwrap();

    let operations = in_progress_operations(path(&fixture)).unwrap();

    assert!(operations.merging);
    assert!(!operations.cherry_picking);
    assert!(matches!(
        abort_cherry_pick(path(&fixture), ENVIRONMENT),
        Err(Error::Validation { .. })
    ));
    assert_eq!(head(&repo), before);
    assert!(merge_head.exists());
}

#[test]
fn aborting_after_a_hand_made_commit_says_that_head_was_kept() {
    let fixture = fixture("cherry-pick-abort-moved");
    let repo = left_over_sequence(&fixture, THEIRS);
    assert_eq!(open_sequence(&fixture), Some(OpenSequence::AbortDiscards));
    let committed = commit_all(&repo, MESSAGE_CONFLICT, Some(head(&repo)));
    assert_eq!(open_sequence(&fixture), Some(OpenSequence::HeadMoved));

    let outcome = abort_cherry_pick(path(&fixture), ENVIRONMENT).unwrap();

    assert_eq!(outcome.commit_oid, committed.to_string());
    assert!(outcome.stderr.is_some());
    assert_no_operation(&fixture);
}

#[test]
fn a_hand_committed_resolution_leaves_the_sequence_resumable() {
    let fixture = fixture("cherry-pick-hand-commit");
    let resolved = left_over_sequence(&fixture, THEIRS);
    commit_all(&resolved, MESSAGE_CONFLICT, Some(head(&resolved)));

    let outcome = continue_cherry_pick(path(&fixture), ENVIRONMENT).unwrap();

    assert!(outcome.conflict.is_none());
    assert!(fixture.local.workdir().unwrap().join(FILE_B).exists());
    assert_no_operation(&fixture);
}

#[test]
fn abort_sequence_restores_head_before_successful_earlier_picks() {
    let fixture = fixture("cherry-pick-abort-sequence");
    let (original, first, conflict, last) = conflicting_sequence(&fixture);
    assert_conflicted(cherry_pick_commits(
        path(&fixture),
        &[first.to_string(), conflict.to_string(), last.to_string()],
        ENVIRONMENT,
    ));
    assert_paused(&fixture);
    assert_ne!(head(&fixture.local), original);
    assert!(fixture.local.workdir().unwrap().join(FILE_A).exists());

    let outcome = abort_cherry_pick(path(&fixture), ENVIRONMENT).unwrap();

    assert_eq!(outcome.commit_oid, original.to_string());
    assert_eq!(head(&fixture.local), original);
    assert!(!fixture.local.workdir().unwrap().join(FILE_A).exists());
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        OURS
    );
    assert_no_operation(&fixture);
}

#[test]
fn skip_conflict_continues_remaining_sequence() {
    let fixture = fixture("cherry-pick-skip");
    let (_, first, conflict, last) = conflicting_sequence(&fixture);
    assert_conflicted(cherry_pick_commits(
        path(&fixture),
        &[first.to_string(), conflict.to_string(), last.to_string()],
        ENVIRONMENT,
    ));
    assert_paused(&fixture);
    let applied = head(&fixture.local);

    let outcome = skip_cherry_pick(path(&fixture), ENVIRONMENT).unwrap();

    let final_commit = fixture.local.head().unwrap().peel_to_commit().unwrap();
    assert!(outcome.conflict.is_none());
    assert_eq!(final_commit.id().to_string(), outcome.commit.commit_oid);
    assert_eq!(final_commit.parent_id(FIRST_PARENT).unwrap(), applied);
    assert_eq!(
        final_commit.message_bytes(),
        fixture.local.find_commit(last).unwrap().message_bytes()
    );
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        OURS
    );
    assert_no_operation(&fixture);
}

#[test]
fn dirty_tracked_worktree_refuses_pick_without_losing_edits() {
    let fixture = fixture("cherry-pick-dirty");
    let (original, _, conflict, _) = conflicting_sequence(&fixture);
    fixture.dirty_worktree();

    let result = cherry_pick_commits(path(&fixture), &[conflict.to_string()], ENVIRONMENT);

    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(head(&fixture.local), original);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT
    );
    assert_no_operation(&fixture);
}

#[test]
fn a_change_the_picked_commit_does_not_touch_stays_and_the_pick_runs() {
    let fixture = fixture("cherry-pick-beside");
    let (original, first, _) = clean_sequence(&fixture);
    fixture.dirty_worktree();

    cherry_pick_commits(path(&fixture), &[first.to_string()], ENVIRONMENT).unwrap();

    assert_ne!(head(&fixture.local), original);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT
    );
}

#[test]
fn a_staged_submodule_commit_refuses_several_picks_before_git_starts() {
    let fixture = fixture("cherry-pick-staged-submodule");
    let (original, first, second) = clean_sequence(&fixture);
    let repo = &fixture.local;
    let mut index = repo.index().unwrap();
    let mut gitlink = index.get_path(Path::new(TRACKED_FILE), 0).unwrap();
    gitlink.mode = u32::from(FileMode::Commit);
    gitlink.id = original;
    gitlink.path = b"module".to_vec();
    index.add(&gitlink).unwrap();
    index.write().unwrap();

    let picks = [first.to_string(), second.to_string()];
    let result = cherry_pick_commits(path(&fixture), &picks, ENVIRONMENT);

    assert!(matches!(result, Err(Error::Validation { .. })), "{result:?}");
    assert_eq!(head(repo), original);
    assert!(!repo.path().join("sequencer").exists());
}

#[test]
fn later_merge_commit_refuses_entire_sequence_before_writes() {
    let fixture = fixture("cherry-pick-merge");
    let (original, first, second) = clean_sequence(&fixture);
    let repo = &fixture.local;
    let first_parent = repo.find_commit(second).unwrap();
    let second_parent = repo.find_commit(original).unwrap();
    let signature = test_signature();
    let merge = repo
        .commit(
            None,
            &signature,
            &signature,
            "Merge source",
            &first_parent.tree().unwrap(),
            &[&first_parent, &second_parent],
        )
        .unwrap();

    let result =
        cherry_pick_commits(path(&fixture), &[first.to_string(), merge.to_string()], ENVIRONMENT);

    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(head(&fixture.local), original);
    assert!(!fixture.local.workdir().unwrap().join(FILE_A).exists());
    assert_no_operation(&fixture);
}

#[test]
fn empty_revision_list_and_option_injection_are_refused() {
    let fixture = fixture("cherry-pick-invalid-input");
    let original = head(&fixture.local);

    assert!(matches!(
        cherry_pick_commits(path(&fixture), &[], ENVIRONMENT),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        cherry_pick_commits(path(&fixture), &["--abort".to_owned()], ENVIRONMENT),
        Err(Error::Validation { .. })
    ));

    assert_eq!(head(&fixture.local), original);
    assert_no_operation(&fixture);
}

#[test]
fn another_operation_refuses_pick_and_cherry_pick_controls() {
    let fixture = fixture("cherry-pick-active-merge");
    let (original, first, _) = clean_sequence(&fixture);
    let merge_head = fixture.local.path().join("MERGE_HEAD");
    std::fs::write(&merge_head, format!("{first}\n")).unwrap();
    assert_eq!(fixture.local.state(), RepositoryState::Merge);

    assert!(matches!(
        cherry_pick_commits(path(&fixture), &[first.to_string()], ENVIRONMENT),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        abort_cherry_pick(path(&fixture), ENVIRONMENT),
        Err(Error::Validation { .. })
    ));

    assert_eq!(head(&fixture.local), original);
    assert!(merge_head.exists());
    std::fs::remove_file(merge_head).unwrap();
    assert_no_operation(&fixture);
}

#[test]
fn scrubbed_cherry_pick_accepts_committer_configuration_without_user_identity() {
    let fixture = fixture("role-identity");
    let (_, first, _) = clean_sequence(&fixture);
    let mut config = fixture.local.config().unwrap();
    config.remove("user.name").unwrap();
    config.remove("user.email").unwrap();
    config.set_str("committer.name", USER_NAME).unwrap();
    config.set_str("committer.email", USER_EMAIL).unwrap();
    let outcome = cherry_pick_commits(path(&fixture), &[first.to_string()], ENVIRONMENT).unwrap();
    assert!(outcome.conflict.is_none());
    assert_eq!(
        fixture.local.head().unwrap().peel_to_commit().unwrap().committer().name().unwrap(),
        USER_NAME
    );
}
