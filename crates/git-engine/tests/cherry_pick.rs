use std::path::Path;

use crate::common;

use common::{
    bare_remote::{BareRemoteFixture, DIRTY_CONTENT, MAIN_REF, TRACKED_FILE},
    commit_all, test_signature, write_file,
};
use git_engine::{
    GitEnvironmentPolicy, abort_cherry_pick, cherry_pick_commits, cherry_pick_in_progress,
    continue_cherry_pick, get_merge_conflicts, resolve_merge_conflicts, skip_cherry_pick,
};
use git2::{Oid, Repository, RepositoryState, build::CheckoutBuilder};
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

fn stage(repo: &Repository, file: &str, content: &str) {
    write_file(repo.workdir().unwrap(), file, content);
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(file)).unwrap();
    index.write().unwrap();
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
fn multiple_picks_follow_requested_order_and_resolve_revision_names() {
    let fixture = fixture("cherry-pick-multiple");
    let (original, first, second) = clean_sequence(&fixture);

    cherry_pick_commits(
        path(&fixture),
        &[SOURCE_BRANCH.to_owned(), format!("{SOURCE_BRANCH}~1")],
        ENVIRONMENT,
    )
    .unwrap();

    let final_commit = fixture.local.head().unwrap().peel_to_commit().unwrap();
    let previous = final_commit.parent(FIRST_PARENT).unwrap();
    assert_eq!(previous.parent_id(FIRST_PARENT).unwrap(), original);
    assert_eq!(
        previous.message_bytes(),
        fixture.local.find_commit(second).unwrap().message_bytes()
    );
    assert_eq!(
        final_commit.message_bytes(),
        fixture.local.find_commit(first).unwrap().message_bytes()
    );
    let tree = final_commit.tree().unwrap();
    assert!(tree.len() >= 3);
    assert!(tree.get_name(FILE_A).is_some());
    assert!(tree.get_name(FILE_B).is_some());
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

#[test]
fn abort_single_conflict_restores_head_and_worktree() {
    let fixture = fixture("cherry-pick-abort-single");
    let (original, _, conflict, _) = conflicting_sequence(&fixture);
    assert_conflicted(cherry_pick_commits(path(&fixture), &[conflict.to_string()], ENVIRONMENT));
    assert_paused(&fixture);

    let outcome = abort_cherry_pick(path(&fixture), ENVIRONMENT).unwrap();

    assert_eq!(outcome.commit_oid, original.to_string());
    assert_eq!(head(&fixture.local), original);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        OURS
    );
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
fn empty_pick_remains_recoverable_and_skip_advances_sequence() {
    let fixture = fixture("cherry-pick-empty");
    let (_, first, second) = clean_sequence(&fixture);
    cherry_pick_commits(path(&fixture), &[first.to_string()], ENVIRONMENT).unwrap();
    let applied = head(&fixture.local);

    let result =
        cherry_pick_commits(path(&fixture), &[first.to_string(), second.to_string()], ENVIRONMENT);

    assert!(matches!(result, Err(Error::Git { .. })), "{result:?}");
    assert!(cherry_pick_in_progress(path(&fixture)).unwrap());
    let index = fixture.local.index().unwrap();
    assert!(index.len() >= 2);
    assert!(!index.has_conflicts());
    skip_cherry_pick(path(&fixture), ENVIRONMENT).unwrap();
    let final_commit = fixture.local.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(final_commit.parent_id(FIRST_PARENT).unwrap(), applied);
    assert_eq!(
        final_commit.message_bytes(),
        fixture.local.find_commit(second).unwrap().message_bytes()
    );
    assert_no_operation(&fixture);
}

#[test]
fn dirty_tracked_worktree_refuses_pick_without_losing_edits() {
    let fixture = fixture("cherry-pick-dirty");
    let (original, first, _) = clean_sequence(&fixture);
    fixture.dirty_worktree();

    let result = cherry_pick_commits(path(&fixture), &[first.to_string()], ENVIRONMENT);

    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(head(&fixture.local), original);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT
    );
    assert_no_operation(&fixture);
}

#[test]
fn dirty_index_refuses_pick_without_losing_staged_changes() {
    let fixture = fixture("cherry-pick-staged");
    let (original, first, _) = clean_sequence(&fixture);
    stage(&fixture.local, TRACKED_FILE, DIRTY_CONTENT);
    let staged = fixture.local.index().unwrap().write_tree().unwrap();

    let result = cherry_pick_commits(path(&fixture), &[first.to_string()], ENVIRONMENT);

    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(head(&fixture.local), original);
    assert_eq!(fixture.local.index().unwrap().write_tree().unwrap(), staged);
    assert_no_operation(&fixture);
}

#[test]
fn invalid_later_revision_refuses_entire_sequence_before_writes() {
    let fixture = fixture("cherry-pick-invalid-later");
    let (original, first, _) = clean_sequence(&fixture);

    let result = cherry_pick_commits(
        path(&fixture),
        &[first.to_string(), "missing-cherry-pick-revision".to_owned()],
        ENVIRONMENT,
    );

    assert!(matches!(result, Err(Error::Git { .. })), "{result:?}");
    assert_eq!(head(&fixture.local), original);
    assert!(!fixture.local.workdir().unwrap().join(FILE_A).exists());
    assert_no_operation(&fixture);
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
fn root_commit_can_be_picked_onto_an_existing_head() {
    let fixture = fixture("cherry-pick-root");
    let repo = &fixture.local;
    let original = head(repo);
    let blob = repo.blob(CONTENT_A.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert(FILE_A, blob, 0o100644).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    let root = repo.commit(None, &signature, &signature, MESSAGE_A, &tree, &[]).unwrap();

    cherry_pick_commits(path(&fixture), &[root.to_string()], ENVIRONMENT).unwrap();

    let final_commit = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(final_commit.parent_id(FIRST_PARENT).unwrap(), original);
    assert_eq!(std::fs::read_to_string(repo.workdir().unwrap().join(FILE_A)).unwrap(), CONTENT_A);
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
fn controls_without_paused_pick_fail_and_preserve_head() {
    let fixture = fixture("cherry-pick-no-active");
    let original = head(&fixture.local);

    assert!(matches!(
        continue_cherry_pick(path(&fixture), ENVIRONMENT),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        abort_cherry_pick(path(&fixture), ENVIRONMENT),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(skip_cherry_pick(path(&fixture), ENVIRONMENT), Err(Error::Validation { .. })));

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
fn missing_committer_identity_refuses_before_writes() {
    let fixture = fixture("cherry-pick-missing-identity");
    let (original, first, _) = clean_sequence(&fixture);
    let mut config = fixture.local.config().unwrap();
    config.set_bool("user.useConfigOnly", true).unwrap();
    config.set_str("user.name", "").unwrap();
    config.set_str("user.email", "").unwrap();
    drop(config);

    let result = cherry_pick_commits(path(&fixture), &[first.to_string()], ENVIRONMENT);

    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(head(&fixture.local), original);
    assert!(!fixture.local.workdir().unwrap().join(FILE_A).exists());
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
