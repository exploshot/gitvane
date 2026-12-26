use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use git_engine::{AbortChoice, GitEnvironmentPolicy, StructuralPolicy};
use git2::{Oid, Repository, RepositoryState, WorktreeAddOptions, build::CheckoutBuilder};
use shared_errors::{CommitCause, DiscardRejection, Error, MergeRecoveryRejection};
use shared_types::{
    ConflictResolution, ConflictResolutionChoice, DiscardOperation, DiscardRestoreStatus,
    MergeRecoveryState, MergeRecoveryToken, MergeStatus,
};
const CONFLICT: &str = "conflict.txt";
const KEEP: &str = "keep.txt";
const HEAD_ONLY: &str = "head-only.txt";
const LANE_SIDE: &str = "lane-side.txt";
const SOURCE_SIDE: &str = "source-side.txt";
const UNTRACKED: &str = "notes.txt";
const LINK: &str = "link";
const SOURCE: &str = "refs/heads/source";
const LANE: &str = "refs/heads/lane";
const ORIGINAL: &str = "ours\n";
const USER_EDIT: &str = "user changes\n";
const CUSTOM_MESSAGE: &str = "x";
const MERGE_MESSAGE_FILE: &str = "MERGE_MSG";
const REJECTING_HOOK: &str = "#!/bin/sh\nexit 1\n";
const COMMIT_MSG_HOOK: &str = "commit-msg";
const HOOKS_DIRECTORY: &str = "hooks";
const HOOK_MODE: u32 = 0o755;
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
                workdir_oid: git_engine::get_merge_conflicts(self.path()).unwrap()[0]
                    .workdir_oid
                    .clone(),
                path: CONFLICT.to_owned(),
                choice: ConflictResolutionChoice::Ours,
            }],
        )
        .unwrap();
    }

    fn stage(&self, path: &str) {
        test_support::write_and_stage(&self.repo, path, USER_EDIT);
    }
}

fn commit_file(repo: &Repository, path: &str, content: &str) -> Oid {
    let signature = git2::Signature::now("Recovery Fixture", "recovery@example.invalid").unwrap();
    test_support::commit_path(repo, path, content, "fixture", &signature)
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
    commit_file(&repo, SOURCE_SIDE, SOURCE_SIDE);
    let theirs = commit_file(&repo, CONFLICT, "theirs\n");
    let base = repo.find_object(base, None).unwrap();
    repo.checkout_tree(&base, Some(CheckoutBuilder::new().force())).unwrap();
    repo.set_head(&initial_ref).unwrap();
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
    test_support::write_and_stage(repo, path, path);
    let signature = test_support::signature("Recovery Fixture", "recovery@example.invalid");
    test_support::commit_staged_to(repo, Some("HEAD"), &parents, "criss-cross", &signature)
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
    assert!(matches!(result, Err(Error::Commit { cause: CommitCause::HookRejected, .. })));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    assert_eq!(std::fs::read(&message_path).unwrap(), before);
}

#[test]
fn lane_merge_abort_preserves_unrelated_unstaged_and_untracked_changes() {
    let fixture = fixture();
    let session = fixture.token();
    std::fs::write(fixture.path.join(KEEP), USER_EDIT).unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), USER_EDIT).unwrap();
    let outcome = git_engine::abort_merge_recovery(
        fixture.path(),
        &session,
        ENVIRONMENT,
        &AbortChoice::default(),
    )
    .unwrap();
    assert!(matches!(outcome.status, MergeStatus::Aborted));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);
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
        git_engine::abort_merge_recovery(
            fixture.path(),
            &session,
            ENVIRONMENT,
            &AbortChoice::default(),
        )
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
        git_engine::abort_merge_recovery(
            fixture.path(),
            session,
            ENVIRONMENT,
            &AbortChoice::default(),
        ),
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
fn lane_merge_recovery_refuses_foreign_operation_markers() {
    let fixture = fixture();
    let session = fixture.token();
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    assert!(!index_before.is_empty());
    let mut refused_population = 0;
    for marker in ["CHERRY_PICK_HEAD", "REVERT_HEAD", "REBASE_HEAD"] {
        let path = fixture.repo.path().join(marker);
        let bytes = format!("{}\n", fixture.theirs);
        std::fs::write(&path, &bytes).unwrap();
        for resume in [false, true] {
            let result = if resume {
                git_engine::resume_merge(fixture.path(), &session, &[], None, ENVIRONMENT, POLICY)
            } else {
                git_engine::abort_merge_recovery(
                    fixture.path(),
                    &session,
                    ENVIRONMENT,
                    &AbortChoice::default(),
                )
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
    assert!(refused_population >= 6);
}

#[test]
fn lane_merge_abort_preserves_changes_present_before_merge_start() {
    let fixture = fixture_with_preexisting_changes(true);
    let session = fixture.token();
    git_engine::abort_merge_recovery(
        fixture.path(),
        &session,
        ENVIRONMENT,
        &AbortChoice::default(),
    )
    .unwrap();
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), USER_EDIT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(UNTRACKED)).unwrap(), USER_EDIT);
}

const NOT_UPTODATE_EDIT: &str = "edited after staging\n";
const CONFLICT_MARKER: &str = "<<<<<<<";
const MERGE_HEAD_FILE: &str = "MERGE_HEAD";
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

#[test]
fn lane_merge_discard_can_be_restored_from_the_ledger() {
    let fixture = fixture();
    let session = fixture.token();
    let conflicted = std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap();
    assert!(conflicted.contains(CONFLICT_MARKER), "fixture must start with a live conflict");
    assert!(fixture.path.join(SOURCE_SIDE).exists());
    fixture.stage(KEEP);
    std::fs::write(fixture.path.join(KEEP), NOT_UPTODATE_EDIT).unwrap();
    let refused = git_engine::abort_merge_recovery(
        fixture.path(),
        &session,
        ENVIRONMENT,
        &AbortChoice::default(),
    );
    assert!(matches!(
        refused,
        Err(Error::MergeRecovery { reason: MergeRecoveryRejection::UnrelatedStagedChanges { .. } })
    ));
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);

    let outcome =
        git_engine::discard_merge_recovery(fixture.path(), &session, ENVIRONMENT, false, &[])
            .unwrap();
    assert!(matches!(outcome.status, MergeStatus::Aborted));
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(), "original keep\n");
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);

    let listing = git_engine::list_discards(fixture.path()).unwrap();
    assert_eq!(listing.entries.len(), 1, "a merge discard must leave exactly one ledger entry");
    assert_eq!(listing.entries[0].operation, DiscardOperation::Merge);
    assert_eq!(outcome.discard.discard_id.as_deref(), Some(listing.entries[0].id.as_str()));

    assert!(!fixture.path.join(SOURCE_SIDE).exists());
    let restored = git_engine::restore_discard(fixture.path(), &listing.entries[0].id).unwrap();
    assert_eq!(restored.status, DiscardRestoreStatus::Applied);
    assert_eq!(
        std::fs::read_to_string(fixture.path.join(KEEP)).unwrap(),
        NOT_UPTODATE_EDIT,
        "restore must bring back the unstaged working-tree edit, not the staged one"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(),
        conflicted,
        "restore must bring back the file exactly as the merge left it, conflict markers included"
    );

    assert!(
        !fixture.path.join(SOURCE_SIDE).exists(),
        "a file the merge itself brought in is not the user's work and must not be saved"
    );

    let reopened = Repository::open(&fixture.path).unwrap();
    assert_eq!(
        reopened.state(),
        RepositoryState::Clean,
        "restoring a merge discard must not resume the merge"
    );
    assert!(!reopened.path().join(MERGE_HEAD_FILE).exists());
    let index = reopened.index().unwrap();
    let entry = index.get_path(Path::new(KEEP), 0).unwrap();
    assert_eq!(
        reopened.find_blob(entry.id).unwrap().content(),
        USER_EDIT.as_bytes(),
        "restore must re-stage the ordinary staged edit"
    );
}

#[test]
fn lane_merge_discard_keeps_a_conflict_resolved_to_the_other_side() {
    let fixture = fixture();
    let session = fixture.token();
    test_support::write_and_stage(&fixture.repo, CONFLICT, "theirs\n");
    assert!(fixture.repo.index().unwrap().get_path(Path::new(CONFLICT), 0).is_some());
    let outcome =
        git_engine::discard_merge_recovery(fixture.path(), &session, ENVIRONMENT, false, &[])
            .unwrap();
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);
    let id = outcome.discard.discard_id.expect("the resolution is the user's work");
    git_engine::restore_discard(fixture.path(), &id).unwrap();
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), "theirs\n");
}

#[test]
fn lane_merge_discard_refusal_leaves_everything_in_place() {
    let fixture = fixture();
    let session = fixture.token();
    let oversized = vec![b'a'; (MAX_FILE_BYTES + 1) as usize];
    std::fs::write(fixture.path.join(KEEP), &oversized).unwrap();
    let index_before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    let merge_head_before = std::fs::read(fixture.repo.path().join(MERGE_HEAD_FILE)).unwrap();
    let conflict_before = std::fs::read(fixture.path.join(CONFLICT)).unwrap();

    let error =
        git_engine::discard_merge_recovery(fixture.path(), &session, ENVIRONMENT, false, &[])
            .unwrap_err();
    let Error::Discard { reason: DiscardRejection::SaveRequired { paths, reason } } = error else {
        panic!("an unsavable file must refuse the discard before touching anything");
    };
    assert_eq!(paths, [KEEP.to_string()]);
    assert!(!reason.is_empty());

    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index_before);
    assert_eq!(
        std::fs::read(fixture.repo.path().join(MERGE_HEAD_FILE)).unwrap(),
        merge_head_before
    );
    assert_eq!(std::fs::read(fixture.path.join(CONFLICT)).unwrap(), conflict_before);
    assert_eq!(std::fs::metadata(fixture.path.join(KEEP)).unwrap().len(), oversized.len() as u64);
    assert!(
        git_engine::list_discards(fixture.path()).unwrap().entries.is_empty(),
        "a refused discard must not leave a ledger entry behind"
    );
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
fn a_hand_resolved_file_is_restorable_after_abort() {
    let fixture = fixture();
    let session = fixture.token();
    std::fs::write(fixture.path.join(CONFLICT), USER_EDIT).unwrap();

    let refused = git_engine::abort_merge_recovery(
        fixture.path(),
        &session,
        ENVIRONMENT,
        &AbortChoice::default(),
    );

    let Err(Error::Discard { reason: DiscardRejection::ChangesByHand { paths } }) = refused else {
        panic!("the abort must name the edited file: {refused:?}");
    };
    assert_eq!(paths, [CONFLICT]);
    assert_eq!(fixture.repo.state(), RepositoryState::Merge);
    let outcome =
        git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT, &keeping())
            .unwrap();
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);
    let id = outcome.discard.discard_id.unwrap();
    let restored = git_engine::restore_discard(fixture.path(), &id).unwrap();
    assert_eq!(restored.status, DiscardRestoreStatus::Applied);
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), USER_EDIT);
}

#[test]
fn a_chosen_side_is_a_change_by_hand_and_an_untouched_merge_is_none() {
    let fixture = fixture();
    let session = fixture.token();
    fixture.resolve();

    let refused = git_engine::abort_merge_recovery(
        fixture.path(),
        &session,
        ENVIRONMENT,
        &AbortChoice::default(),
    );

    assert!(matches!(
        refused,
        Err(Error::Discard { reason: DiscardRejection::ChangesByHand { .. } })
    ));

    let untouched = self::fixture();
    let session = untouched.token();
    let outcome = git_engine::abort_merge_recovery(
        untouched.path(),
        &session,
        ENVIRONMENT,
        &AbortChoice::default(),
    )
    .unwrap();
    assert_eq!(outcome.discard.discard_id, None);
    assert!(git_engine::list_discards(untouched.path()).unwrap().entries.is_empty());
}

fn keeping() -> AbortChoice {
    AbortChoice { keep_changes: true, ..AbortChoice::default() }
}

#[test]
fn an_abort_goes_on_without_a_backup_once_confirmed() {
    let fixture = fixture();
    let session = fixture.token();
    let oversized = vec![b'a'; (MAX_FILE_BYTES + 1) as usize];
    std::fs::write(fixture.path.join(CONFLICT), &oversized).unwrap();

    let refused =
        git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT, &keeping());

    let Err(Error::Discard { reason: DiscardRejection::SaveRequired { paths, .. } }) = refused
    else {
        panic!("an unsavable file must ask first: {refused:?}");
    };
    let confirmed =
        AbortChoice { confirm_without_backup: true, confirmed_unsaved_paths: paths, ..keeping() };
    git_engine::abort_merge_recovery(fixture.path(), &session, ENVIRONMENT, &confirmed).unwrap();
    assert_eq!(fixture.repo.state(), RepositoryState::Clean);
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT)).unwrap(), ORIGINAL);
}

#[test]
fn a_recorded_resolution_is_no_change_by_hand() {
    let (directory, repo) = test_support::repository();
    let root = directory.path();
    let path = root.to_str().unwrap();
    test_support::git(root, &["config", "user.name", "Recovery Fixture"]);
    test_support::git(root, &["config", "user.email", "recovery@example.invalid"]);
    test_support::git(root, &["config", "rerere.enabled", "true"]);
    commit_file(&repo, CONFLICT, "base\n");
    test_support::git(root, &["checkout", "-qb", "source"]);
    commit_file(&repo, CONFLICT, "theirs\n");
    test_support::git(root, &["checkout", "-q", "-"]);
    commit_file(&repo, CONFLICT, ORIGINAL);
    let stopped = test_support::git_command(root).args(["merge", "source"]).output().unwrap();
    assert!(!stopped.status.success());
    std::fs::write(root.join(CONFLICT), USER_EDIT).unwrap();
    test_support::git(root, &["commit", "-qam", "resolved"]);
    test_support::git(root, &["reset", "-q", "--hard", "HEAD~1"]);

    git_engine::start_merge(path, "source", false, None, ENVIRONMENT, POLICY).unwrap();

    assert_eq!(std::fs::read_to_string(root.join(CONFLICT)).unwrap(), USER_EDIT);
    let state = git_engine::merge_recovery_state(path).unwrap();
    let session = state.session().unwrap();
    git_engine::abort_merge_recovery(path, session, ENVIRONMENT, &AbortChoice::default()).unwrap();
}

#[test]
fn a_linked_conflict_next_to_a_text_conflict_does_not_stop_a_merge_with_rerere() {
    let (directory, repo) = test_support::repository();
    let root = directory.path();
    let link = root.join(LINK);
    let relink = |target: &str| {
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(target, &link).unwrap();
        test_support::git(root, &["commit", "-qam", target]);
    };
    test_support::git(root, &["config", "user.name", "Recovery Fixture"]);
    test_support::git(root, &["config", "user.email", "recovery@example.invalid"]);
    test_support::git(root, &["config", "rerere.enabled", "true"]);
    for name in ["one", "two", "three"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    std::os::unix::fs::symlink("one", &link).unwrap();
    test_support::git(root, &["add", LINK]);
    commit_file(&repo, CONFLICT, "base\n");
    test_support::git(root, &["checkout", "-qb", "source"]);
    commit_file(&repo, CONFLICT, "theirs\n");
    relink("two");
    test_support::git(root, &["checkout", "-q", "-"]);
    commit_file(&repo, CONFLICT, ORIGINAL);
    relink("three");

    let outcome =
        git_engine::start_merge(root.to_str().unwrap(), "source", false, None, ENVIRONMENT, POLICY)
            .unwrap();

    assert!(matches!(outcome.status, MergeStatus::Conflicted));
}
