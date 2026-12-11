use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use git_engine::{GitEnvironmentPolicy, StructuralPolicy};
use git2::{Oid, Repository, RepositoryState, WorktreeAddOptions, build::CheckoutBuilder};
use shared_errors::{Error, MergeRecoveryRejection};
use shared_types::{
    ConflictResolution, ConflictResolutionChoice, MergeRecoveryState, MergeRecoveryToken,
    MergeStatus,
};

const TIMESTAMP_ADVANCE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
const CONFLICT: &str = "conflict.txt";
const KEEP: &str = "keep.txt";
const HEAD_ONLY: &str = "head-only.txt";
const LITERAL_PATH: &str = "literal [*]?.txt";
const LANE_SIDE: &str = "lane-side.txt";
const SOURCE_SIDE: &str = "source-side.txt";
const UNTRACKED: &str = "notes.txt";
const SOURCE: &str = "refs/heads/source";
const LANE: &str = "refs/heads/lane";
const ORIGINAL: &str = "ours\n";
const USER_EDIT: &str = "user changes\n";
const CUSTOM_MESSAGE: &str = "x";
const MERGE_MESSAGE_FILE: &str = "MERGE_MSG";
const BLANK_MESSAGE: &str = " \t\n ";
const MULTILINE_MESSAGE: &str = "subject line\n\n# kept heading\nsecond body line\n";
const REJECTING_HOOK: &str = "#!/bin/sh\nexit 1\n";
const COMMIT_MSG_HOOK: &str = "commit-msg";
const HOOKS_DIRECTORY: &str = "hooks";
const HOOK_MODE: u32 = 0o755;
const UNSTAGED_EDIT: &str = "later unstaged changes\n";
const ENVIRONMENT: GitEnvironmentPolicy = GitEnvironmentPolicy::ScrubInherited;
const POLICY: StructuralPolicy = StructuralPolicy::Disabled;

struct Fixture {
    _directory: tempfile::TempDir,
    path: PathBuf,
    repo: Repository,
    ours: Oid,
    theirs: Oid,
}

impl Fixture {
    fn path(&self) -> &str {
        self.path.to_str().unwrap()
    }

    fn token(&self) -> MergeRecoveryToken {
        let state = git_engine::merge_recovery_state(self.path()).unwrap();
        state.session().unwrap().clone()
    }

    fn resolve(&self) {
        git_engine::resolve_merge_conflicts(
            self.path(),
            &[ConflictResolution {
                path: CONFLICT.to_owned(),
                choice: ConflictResolutionChoice::Ours,
            }],
        )
        .unwrap();
    }

    fn stage(&self, path: &str) {
        std::fs::write(self.path.join(path), USER_EDIT).unwrap();
        let mut index = self.repo.index().unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
    }
}

fn commit_file(repo: &Repository, path: &str, content: &str) -> Oid {
    std::fs::write(repo.workdir().unwrap().join(path), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Recovery Fixture", "recovery@example.invalid").unwrap();
    let parents = match repo.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let parents: Vec<_> = parents.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parents).unwrap()
}

fn fixture() -> Fixture {
    fixture_with_preexisting_changes(false)
}

fn fixture_with_preexisting_changes(dirty: bool) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("main");
    let repo = Repository::init(&root).unwrap();
    repo.config().unwrap().set_str("user.name", "Recovery Fixture").unwrap();
    repo.config().unwrap().set_str("user.email", "recovery@example.invalid").unwrap();
    commit_file(&repo, KEEP, "original keep\n");
    let base = commit_file(&repo, CONFLICT, "base\n");
    let initial_ref = repo.head().unwrap().name().unwrap().to_owned();
    repo.branch("source", &repo.find_commit(base).unwrap(), false).unwrap();
    repo.set_head(SOURCE).unwrap();
    let theirs = commit_file(&repo, CONFLICT, "theirs\n");
    repo.set_head(&initial_ref).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_file(&repo, HEAD_ONLY, ORIGINAL);
    let ours = commit_file(&repo, CONFLICT, ORIGINAL);
    let lane = repo.branch("lane", &repo.find_commit(ours).unwrap(), false).unwrap();
    let path = directory.path().join("lane");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(lane.get()));
    repo.worktree("lane", &path, Some(&options)).unwrap();
    let repo = Repository::open(&path).unwrap();
    if dirty {
        std::fs::write(path.join(KEEP), USER_EDIT).unwrap();
        std::fs::write(path.join(UNTRACKED), USER_EDIT).unwrap();
    }
    start_lane_merge(directory, path, repo, ours, theirs)
}

fn start_lane_merge(
    directory: tempfile::TempDir,
    path: PathBuf,
    repo: Repository,
    ours: Oid,
    theirs: Oid,
) -> Fixture {
    let outcome =
        git_engine::start_merge(path.to_str().unwrap(), SOURCE, false, None, ENVIRONMENT, POLICY)
            .unwrap();
    assert!(matches!(outcome.status, MergeStatus::Conflicted));
    Fixture { _directory: directory, path, repo, ours, theirs }
}

fn commit_merge(repo: &Repository, path: &str, parents: [Oid; 2]) -> Oid {
    std::fs::write(repo.workdir().unwrap().join(path), path).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Recovery Fixture", "recovery@example.invalid").unwrap();
    let first = repo.find_commit(parents[0]).unwrap();
    let second = repo.find_commit(parents[1]).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "criss-cross", &tree, &[&first, &second])
        .unwrap()
}

fn criss_cross_fixture() -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("main");
    let repo = Repository::init(&root).unwrap();
    repo.config().unwrap().set_str("user.name", "Recovery Fixture").unwrap();
    repo.config().unwrap().set_str("user.email", "recovery@example.invalid").unwrap();
    let base = commit_file(&repo, CONFLICT, "base\n");
    let initial_ref = repo.head().unwrap().name().unwrap().to_owned();
    repo.branch("source", &repo.find_commit(base).unwrap(), false).unwrap();
    let lane_side = commit_file(&repo, LANE_SIDE, LANE_SIDE);
    repo.set_head(SOURCE).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    let source_side = commit_file(&repo, SOURCE_SIDE, SOURCE_SIDE);
    repo.set_head(&initial_ref).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_merge(&repo, SOURCE_SIDE, [lane_side, source_side]);
    let ours = commit_file(&repo, CONFLICT, ORIGINAL);
    repo.set_head(SOURCE).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_merge(&repo, LANE_SIDE, [source_side, lane_side]);
    let theirs = commit_file(&repo, CONFLICT, "theirs\n");
    repo.set_head(&initial_ref).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    assert_eq!(repo.merge_bases(ours, theirs).unwrap().len(), 2);
    let lane = repo.branch("lane", &repo.find_commit(ours).unwrap(), false).unwrap();
    let path = directory.path().join("lane");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(lane.get()));
    repo.worktree("lane", &path, Some(&options)).unwrap();
    let repo = Repository::open(&path).unwrap();
    start_lane_merge(directory, path, repo, ours, theirs)
}

#[test]
fn interrupted_lane_merge_discovery_survives_reopen_and_serialization() {
    let fixture = fixture();
    let state = git_engine::merge_recovery_state(fixture.path()).unwrap();
    let MergeRecoveryState::Conflicted { session, pending_conflicts } = state else {
        panic!("conflicted lane merge must be discoverable");
    };
    let conflict_population = pending_conflicts.len();
    assert!(conflict_population >= 1);
    assert_eq!(pending_conflicts, [CONFLICT]);
    assert_eq!(session.worktree_path, fixture.path.canonicalize().unwrap().to_str().unwrap());
    assert_eq!(session.head_ref.as_deref(), Some(LANE));
    assert_eq!(session.head_oid, fixture.ours.to_string());
    assert_eq!(session.merge_head_oid, fixture.theirs.to_string());
    let encoded = serde_json::to_vec(&session).unwrap();
    let restored: MergeRecoveryToken = serde_json::from_slice(&encoded).unwrap();
    let reopened = Repository::open(&fixture.path).unwrap();
    assert_eq!(reopened.state(), RepositoryState::Merge);
    assert_eq!(fixture.token(), restored);
}

#[test]
fn resolved_lane_merge_resumes_with_original_recovery_token() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    assert!(matches!(
        git_engine::merge_recovery_state(fixture.path()).unwrap(),
        MergeRecoveryState::Ready { .. }
    ));
    assert_eq!(session, fixture.token());
    let outcome =
        git_engine::resume_merge(fixture.path(), &session, &[], None, ENVIRONMENT, POLICY).unwrap();
    assert!(matches!(outcome.status, MergeStatus::Merged));
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let parent_population = head.parent_count();
    assert!(parent_population >= 2);
    assert_eq!(parent_population, 2);
    assert_eq!(head.parent_id(0).unwrap(), fixture.ours);
    assert_eq!(head.parent_id(1).unwrap(), fixture.theirs);
    assert!(matches!(
        git_engine::merge_recovery_state(fixture.path()).unwrap(),
        MergeRecoveryState::Idle
    ));
}

#[test]
fn lane_merge_resume_with_a_message_sets_the_subject_and_keeps_both_parents() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    let outcome = git_engine::resume_merge(
        fixture.path(),
        &session,
        &[],
        Some(CUSTOM_MESSAGE),
        ENVIRONMENT,
        POLICY,
    )
    .unwrap();
    assert!(matches!(outcome.status, MergeStatus::Merged));
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.summary(), Ok(Some(CUSTOM_MESSAGE)));
    let parent_population = head.parent_count();
    assert!(parent_population >= 2);
    assert_eq!(parent_population, 2);
    assert_eq!(head.parent_id(0).unwrap(), fixture.ours);
    assert_eq!(head.parent_id(1).unwrap(), fixture.theirs);
}

#[test]
fn lane_merge_resume_without_a_message_keeps_the_default_subject() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    let default_message =
        std::fs::read_to_string(fixture.repo.path().join(MERGE_MESSAGE_FILE)).unwrap();
    let default_subject = default_message.lines().next().unwrap().to_owned();
    assert!(!default_subject.is_empty());
    assert_ne!(default_subject, CUSTOM_MESSAGE);
    git_engine::resume_merge(fixture.path(), &session, &[], None, ENVIRONMENT, POLICY).unwrap();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.summary(), Ok(Some(default_subject.as_str())));
}

#[test]
fn lane_merge_resume_rejects_a_message_containing_nul() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    let result =
        git_engine::resume_merge(fixture.path(), &session, &[], Some("a\0b"), ENVIRONMENT, POLICY);
    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
}

#[test]
fn lane_merge_resume_rejects_a_blank_message_and_keeps_the_merge_message() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    let message_path = fixture.repo.path().join(MERGE_MESSAGE_FILE);
    let before = std::fs::read(&message_path).unwrap();
    assert!(!before.is_empty());
    let result = git_engine::resume_merge(
        fixture.path(),
        &session,
        &[],
        Some(BLANK_MESSAGE),
        ENVIRONMENT,
        POLICY,
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    assert_eq!(std::fs::read(&message_path).unwrap(), before);
}

#[test]
fn lane_merge_resume_restores_the_merge_message_when_a_commit_hook_rejects() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    let hooks = fixture.repo.commondir().join(HOOKS_DIRECTORY);
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join(COMMIT_MSG_HOOK);
    std::fs::write(&hook, REJECTING_HOOK).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(HOOK_MODE)).unwrap();
    let message_path = fixture.repo.path().join(MERGE_MESSAGE_FILE);
    let before = std::fs::read(&message_path).unwrap();
    assert!(!before.is_empty());
    let result = git_engine::resume_merge(
        fixture.path(),
        &session,
        &[],
        Some(CUSTOM_MESSAGE),
        ENVIRONMENT,
        POLICY,
    );
    assert!(matches!(result, Err(Error::Git { .. })));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    assert_eq!(std::fs::read(&message_path).unwrap(), before);
}

#[test]
fn lane_merge_resume_keeps_a_multiline_message_verbatim() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    git_engine::resume_merge(
        fixture.path(),
        &session,
        &[],
        Some(MULTILINE_MESSAGE),
        ENVIRONMENT,
        POLICY,
    )
    .unwrap();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.message(), Ok(MULTILINE_MESSAGE));
}

#[test]
fn lane_merge_abort_preserves_unrelated_unstaged_and_untracked_changes() {
    let fixture = fixture();
    let session = fixture.token();
    std::fs::write(fixture.path.join(KEEP), USER_EDIT).unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), USER_EDIT).unwrap();
    let outcome = git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT).unwrap();
    assert!(matches!(outcome.status, MergeStatus::Aborted));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), USER_EDIT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(UNTRACKED)).unwrap(), USER_EDIT);
}

#[test]
fn lane_merge_resume_preserves_unrelated_unstaged_and_untracked_changes() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    std::fs::write(fixture.path.join(KEEP), USER_EDIT).unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), USER_EDIT).unwrap();
    git_engine::resume_merge(fixture.path(), &session, &[], None, ENVIRONMENT, POLICY).unwrap();
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), USER_EDIT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(UNTRACKED)).unwrap(), USER_EDIT);
}

fn unrelated_staged_refusal(resume: bool) {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    fixture.stage(KEEP);
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    assert!(!index_before.is_empty());
    let result = if resume {
        git_engine::resume_merge(fixture.path(), &session, &[], None, ENVIRONMENT, POLICY)
    } else {
        git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT)
    };
    let Error::MergeRecovery { reason: MergeRecoveryRejection::UnrelatedStagedChanges { paths } } =
        result.unwrap_err()
    else {
        panic!("unrelated staging must be refused");
    };
    let refused_population = paths.len();
    assert!(refused_population >= 1);
    assert_eq!(paths, [KEEP]);
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index_before);
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), USER_EDIT);
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
}

#[test]
fn lane_merge_resume_refuses_unrelated_staged_changes() {
    unrelated_staged_refusal(true);
}

#[test]
fn lane_merge_abort_refuses_unrelated_staged_changes() {
    unrelated_staged_refusal(false);
}

fn resume_refusal(fixture: &Fixture, resolution_paths: &[String]) -> MergeRecoveryRejection {
    let session = fixture.token();
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    assert!(!index_before.is_empty());
    let error = git_engine::resume_merge(
        fixture.path(),
        &session,
        resolution_paths,
        None,
        ENVIRONMENT,
        POLICY,
    )
    .unwrap_err();
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index_before);
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    assert_eq!(fixture.token(), session);
    let Error::MergeRecovery { reason } = error else {
        panic!("merge recovery refusal expected");
    };
    reason
}

#[test]
fn lane_merge_resume_includes_selected_head_only_and_literal_resolution_paths() {
    let fixture = fixture();
    let session = fixture.token();
    let ours = fixture.repo.find_commit(fixture.ours).unwrap();
    let theirs = fixture.repo.find_commit(fixture.theirs).unwrap();
    let base = fixture.repo.merge_base(fixture.ours, fixture.theirs).unwrap();
    assert!(ours.tree().unwrap().get_path(Path::new(HEAD_ONLY)).is_ok());
    assert!(theirs.tree().unwrap().get_path(Path::new(HEAD_ONLY)).is_err());
    assert!(
        fixture
            .repo
            .find_commit(base)
            .unwrap()
            .tree()
            .unwrap()
            .get_path(Path::new(HEAD_ONLY))
            .is_err()
    );
    fixture.resolve();
    fixture.stage(HEAD_ONLY);
    fixture.stage(LITERAL_PATH);
    assert_eq!(
        resume_refusal(&fixture, &[]),
        MergeRecoveryRejection::UnrelatedStagedChanges {
            paths: vec![HEAD_ONLY.to_owned(), LITERAL_PATH.to_owned()]
        }
    );
    std::fs::write(fixture.path.join(HEAD_ONLY), UNSTAGED_EDIT).unwrap();
    let outcome = git_engine::resume_merge(
        fixture.path(),
        &session,
        &[HEAD_ONLY.to_owned(), LITERAL_PATH.to_owned()],
        None,
        ENVIRONMENT,
        POLICY,
    )
    .unwrap();
    assert!(matches!(outcome.status, MergeStatus::Merged));
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_count(), 2);
    assert_eq!(head.parent_id(0).unwrap(), fixture.ours);
    assert_eq!(head.parent_id(1).unwrap(), fixture.theirs);
    let tree = head.tree().unwrap();
    assert!(!tree.is_empty());
    for path in [HEAD_ONLY, LITERAL_PATH] {
        let entry = tree.get_path(Path::new(path)).unwrap();
        let blob = fixture.repo.find_blob(entry.id()).unwrap();
        assert_eq!(blob.content(), USER_EDIT.as_bytes());
    }
    assert_eq!(std::fs::read_to_string(fixture.path.join(HEAD_ONLY)).unwrap(), UNSTAGED_EDIT);
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
}

#[test]
fn lane_merge_resume_selection_does_not_authorize_other_staged_paths() {
    let fixture = fixture();
    fixture.resolve();
    fixture.stage(HEAD_ONLY);
    fixture.stage(KEEP);
    assert_eq!(
        resume_refusal(&fixture, &[HEAD_ONLY.to_owned()]),
        MergeRecoveryRejection::UnrelatedStagedChanges { paths: vec![KEEP.to_owned()] }
    );
    assert_eq!(std::fs::read_to_string(fixture.path.join(HEAD_ONLY)).unwrap(), USER_EDIT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), USER_EDIT);
}

#[test]
fn lane_merge_resume_includes_a_selected_head_only_deletion() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    std::fs::remove_file(fixture.path.join(HEAD_ONLY)).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new(HEAD_ONLY)).unwrap();
    index.write().unwrap();
    assert_eq!(
        resume_refusal(&fixture, &[]),
        MergeRecoveryRejection::UnrelatedStagedChanges { paths: vec![HEAD_ONLY.to_owned()] }
    );
    git_engine::resume_merge(
        fixture.path(),
        &session,
        &[HEAD_ONLY.to_owned()],
        None,
        ENVIRONMENT,
        POLICY,
    )
    .unwrap();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_count(), 2);
    assert_eq!(head.parent_id(0).unwrap(), fixture.ours);
    assert_eq!(head.parent_id(1).unwrap(), fixture.theirs);
    let tree = head.tree().unwrap();
    assert!(!tree.is_empty());
    assert!(tree.get_path(Path::new(HEAD_ONLY)).is_err());
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
}

#[test]
fn lane_merge_resume_requires_exact_staged_resolution_paths() {
    let fixture = fixture();
    fixture.resolve();
    fixture.stage(HEAD_ONLY);
    std::fs::write(fixture.path.join(KEEP), UNSTAGED_EDIT).unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), UNSTAGED_EDIT).unwrap();
    for path in [
        "missing.txt".to_owned(),
        KEEP.to_owned(),
        UNTRACKED.to_owned(),
        fixture.path.join(HEAD_ONLY).to_str().unwrap().to_owned(),
        format!("../{HEAD_ONLY}"),
        format!("./{HEAD_ONLY}"),
        "head-*.txt".to_owned(),
        ".".to_owned(),
        String::new(),
    ] {
        assert_eq!(
            resume_refusal(&fixture, &[HEAD_ONLY.to_owned(), path.clone()]),
            MergeRecoveryRejection::ResolutionPathNotStaged { path }
        );
    }
    assert_eq!(std::fs::read_to_string(fixture.path.join(HEAD_ONLY)).unwrap(), USER_EDIT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), UNSTAGED_EDIT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(UNTRACKED)).unwrap(), UNSTAGED_EDIT);
}

#[test]
fn lane_merge_resume_refuses_unresolved_conflicts() {
    let fixture = fixture();
    fixture.stage(HEAD_ONLY);
    for resolution_paths in [Vec::new(), vec![HEAD_ONLY.to_owned()]] {
        assert_eq!(
            resume_refusal(&fixture, &resolution_paths),
            MergeRecoveryRejection::UnresolvedConflicts { paths: vec![CONFLICT.to_owned()] }
        );
    }
}

fn assert_stale_both(fixture: &Fixture, session: &MergeRecoveryToken) {
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    assert!(!index_before.is_empty());
    for result in [
        git_engine::abort_merge_recovery(fixture.path(), session, ENVIRONMENT),
        git_engine::resume_merge(fixture.path(), session, &[], None, ENVIRONMENT, POLICY),
        git_engine::resume_merge(
            fixture.path(),
            session,
            &[HEAD_ONLY.to_owned()],
            None,
            ENVIRONMENT,
            POLICY,
        ),
    ] {
        assert!(matches!(
            result,
            Err(Error::MergeRecovery { reason: MergeRecoveryRejection::Stale })
        ));
    }
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index_before);
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
}

#[test]
fn lane_merge_recovery_refuses_changed_head() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.repo.find_reference(LANE).unwrap().set_target(fixture.theirs, "stale fixture").unwrap();
    assert_stale_both(&fixture, &session);
}

#[test]
fn lane_merge_recovery_refuses_changed_merge_head() {
    let fixture = fixture();
    let session = fixture.token();
    std::fs::write(fixture.repo.path().join("MERGE_HEAD"), format!("{}\n", fixture.ours)).unwrap();
    assert_stale_both(&fixture, &session);
}

#[test]
fn lane_merge_recovery_refuses_changed_original_head() {
    let fixture = fixture();
    let session = fixture.token();
    std::fs::write(fixture.repo.path().join("ORIG_HEAD"), format!("{}\n", fixture.theirs)).unwrap();
    assert_stale_both(&fixture, &session);
}

#[test]
fn lane_merge_recovery_refuses_merge_head_replacement_with_identical_content() {
    let fixture = fixture();
    let session = fixture.token();
    let merge_head = fixture.repo.path().join("MERGE_HEAD");
    let original = fixture.repo.path().join("MERGE_HEAD.old");
    std::fs::rename(&merge_head, &original).unwrap();
    std::fs::copy(&original, &merge_head).unwrap();
    assert_stale_both(&fixture, &session);
}

#[test]
fn lane_merge_recovery_refuses_in_place_merge_head_aba() {
    let fixture = fixture();
    let session = fixture.token();
    let merge_head = fixture.repo.path().join("MERGE_HEAD");
    let original = std::fs::read(&merge_head).unwrap();
    let stamps = |path: &Path| {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(path).unwrap();
        (metadata.mtime(), metadata.mtime_nsec(), metadata.ctime(), metadata.ctime_nsec())
    };
    let before = stamps(&merge_head);
    let started = std::time::Instant::now();
    while stamps(&merge_head) == before {
        assert!(started.elapsed() < TIMESTAMP_ADVANCE_DEADLINE);
        std::fs::write(&merge_head, format!("{}\n", fixture.ours)).unwrap();
        std::fs::write(&merge_head, &original).unwrap();
    }
    assert_stale_both(&fixture, &session);
}

#[test]
fn lane_merge_recovery_refuses_a_different_worktree_token() {
    let fixture = fixture();
    let mut session = fixture.token();
    session.worktree_path.push_str("-other");
    assert_stale_both(&fixture, &session);
}

#[test]
fn lane_merge_recovery_refuses_branch_integration_ownership() {
    let fixture = fixture();
    let session = fixture.token();
    std::fs::write(fixture.repo.path().join("gitvane-branch-integration.json"), b"{}").unwrap();
    let error =
        git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT).unwrap_err();
    assert!(matches!(
        error,
        Error::MergeRecovery { reason: MergeRecoveryRejection::IncompatibleOperation { .. } }
    ));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
}

#[test]
fn lane_merge_recovery_refuses_foreign_operation_markers() {
    let fixture = fixture();
    let session = fixture.token();
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    assert!(!index_before.is_empty());
    let mut refused_population = 0;
    for marker in ["MERGE_AUTOSTASH", "CHERRY_PICK_HEAD", "REVERT_HEAD", "REBASE_HEAD"] {
        let path = fixture.repo.path().join(marker);
        let bytes = format!("{}\n", fixture.theirs);
        std::fs::write(&path, &bytes).unwrap();
        for resume in [false, true] {
            let result = if resume {
                git_engine::resume_merge(fixture.path(), &session, &[], None, ENVIRONMENT, POLICY)
            } else {
                git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT)
            };
            assert!(matches!(
                result,
                Err(Error::MergeRecovery {
                    reason: MergeRecoveryRejection::IncompatibleOperation { .. }
                })
            ));
            refused_population += 1;
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
        assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
        assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index_before);
        std::fs::remove_file(path).unwrap();
    }
    assert!(refused_population >= 8);
}

#[test]
fn lane_merge_abort_preserves_changes_present_before_merge_start() {
    let fixture = fixture_with_preexisting_changes(true);
    let session = fixture.token();
    git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT).unwrap();
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), USER_EDIT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(UNTRACKED)).unwrap(), USER_EDIT);
}

const DISCARD_BACKUP_DIRECTORY: &str = "gitvane-merge-discard";
const DISCARD_INDEX_FILE: &str = "index";
const DISCARD_HEAD_FILE: &str = "HEAD";
const DISCARD_MERGE_HEAD_FILE: &str = "MERGE_HEAD";
const DISCARD_MERGE_MESSAGE_FILE: &str = "MERGE_MSG";
const NOT_UPTODATE_EDIT: &str = "edited after staging\n";

#[test]
fn lane_merge_discard_ends_an_unreconcilable_merge_and_keeps_a_restoring_backup() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();
    fixture.stage(KEEP);
    std::fs::write(fixture.path.join(KEEP), NOT_UPTODATE_EDIT).unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), USER_EDIT).unwrap();
    let refused = git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT);
    assert!(matches!(
        refused,
        Err(Error::MergeRecovery { reason: MergeRecoveryRejection::UnrelatedStagedChanges { .. } })
    ));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    let outcome =
        git_engine::discard_merge_recovery(fixture.path(), &session, ENVIRONMENT).unwrap();
    assert!(matches!(outcome.status, MergeStatus::Aborted));
    let backup = PathBuf::from(outcome.discard_backup.unwrap());
    assert!(backup.starts_with(fixture.repo.commondir().join(DISCARD_BACKUP_DIRECTORY)));
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), "original keep\n");
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);
    let entries: Vec<String> = std::fs::read_dir(&backup)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let expected_files = [
        DISCARD_MERGE_HEAD_FILE,
        DISCARD_MERGE_MESSAGE_FILE,
        DISCARD_HEAD_FILE,
        DISCARD_INDEX_FILE,
        git_engine::MERGE_DISCARD_WORKING_PATCH,
    ];
    assert!(entries.len() >= expected_files.len());
    for file in expected_files {
        assert!(entries.iter().any(|name| name == file), "{file} missing from {entries:?}");
    }
    assert_eq!(
        std::fs::read_to_string(backup.join(DISCARD_MERGE_HEAD_FILE)).unwrap().trim(),
        fixture.theirs.to_string()
    );
    let patch = backup.join(git_engine::MERGE_DISCARD_WORKING_PATCH);
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["apply", "--whitespace=nowarn"])
        .arg(&patch)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), NOT_UPTODATE_EDIT);
}

#[test]
fn criss_cross_lane_merge_resumes_after_resolution() {
    let fixture = criss_cross_fixture();
    let session = fixture.token();
    fixture.resolve();
    let outcome =
        git_engine::resume_merge(fixture.path(), &session, &[], None, ENVIRONMENT, POLICY).unwrap();
    assert!(matches!(outcome.status, MergeStatus::Merged));
    let commit = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.parent_id(0).unwrap(), fixture.ours);
    assert_eq!(commit.parent_id(1).unwrap(), fixture.theirs);
}

#[test]
fn criss_cross_lane_merge_aborts() {
    let fixture = criss_cross_fixture();
    let session = fixture.token();
    let outcome = git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT).unwrap();
    assert!(matches!(outcome.status, MergeStatus::Aborted));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
}
