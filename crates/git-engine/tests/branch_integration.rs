use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use test_support::commit_blob_tree;

use git2::{Oid, Repository, Signature, WorktreeAddOptions, build::CheckoutBuilder};
use shared_errors::{BranchIntegrationRejection, Error};
use shared_types::{
    BranchIntegrationBlockReason, BranchIntegrationOperation, BranchIntegrationOutcome,
    BranchIntegrationRequest, ConflictResolution, ConflictResolutionChoice,
};
use tempfile::TempDir;

const MAIN: &str = "refs/heads/main";
const FEATURE: &str = "refs/heads/feature";
const ALTERNATE: &str = "refs/heads/alternate";
const RELEASE: &str = "refs/heads/release";
const RESERVATION_LOCK_FILE: &str = "gitvane-checkout.lock";
const FILE: &str = "file.txt";
const OTHER: &str = "other.txt";
const BASE_CONTENT: &str = "base\n";
const FEATURE_CONTENT: &str = "feature\n";
const MAIN_CONTENT: &str = "main\n";
const REBASE_SESSION_FILE: &str = "ngg-rebase-session.json";
const INTEGRATION_SESSION_FILE: &str = "gitvane-branch-integration.json";
const DAMAGED_WORKTREE: &str = "damaged-integration";
const DAMAGED_MARKER: &str = "{damaged";
const INDEX_DATE_LEAD: Duration = Duration::from_secs(2);

struct Fixture {
    directory: TempDir,
    path: PathBuf,
    repository: Repository,
    base: Oid,
    feature: Oid,
}

struct RebaseConflict {
    request: BranchIntegrationRequest,
    worktree_path: String,
    source_path: String,
    pause: shared_types::RebasePause,
    paths: Vec<String>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repo");
        let repository = Repository::init(&path).expect("initialize repository");
        test_support::configure_identity(
            &repository,
            "Branch integration fixture",
            "integration@example.test",
        );
        let base = commit(&repository, MAIN, &[], &[(FILE, BASE_CONTENT)], "base");
        let feature = commit(&repository, FEATURE, &[base], &[(FILE, FEATURE_CONTENT)], "feature");
        repository.set_head(MAIN).expect("main checkout");
        checkout(&repository);
        Self { directory, path, repository, base, feature }
    }

    fn path(&self) -> &str {
        self.path.to_str().expect("utf8 path")
    }

    fn request(
        &self,
        target: &str,
        target_oid: Oid,
        operation: BranchIntegrationOperation,
    ) -> BranchIntegrationRequest {
        BranchIntegrationRequest {
            source_ref: FEATURE.to_owned(),
            target_ref: target.to_owned(),
            expected_source_oid: self.feature.to_string(),
            expected_target_oid: target_oid.to_string(),
            operation,
        }
    }

    fn integrate(
        &self,
        request: &BranchIntegrationRequest,
    ) -> Result<BranchIntegrationOutcome, Error> {
        git_engine::integrate_branches(
            self.path(),
            request,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
    }

    fn start_rebase(&self, active_source: bool) -> RebaseConflict {
        self.rebase_onto(self.conflicting_main(), active_source)
    }

    fn rebase_onto(&self, main: Oid, active_source: bool) -> RebaseConflict {
        if active_source {
            self.repository.set_head(FEATURE).expect("source checkout");
        }
        checkout(&self.repository);
        date_index_after_its_files(&self.repository);
        let request = self.request(MAIN, main, BranchIntegrationOperation::Rebase);
        let BranchIntegrationOutcome::Conflicted {
            worktree_path,
            source_worktree_path: Some(source_path),
            pause: Some(pause),
            paths,
            ..
        } = self.integrate(&request).expect("conflict")
        else {
            panic!("expected paused rebase")
        };
        RebaseConflict { request, worktree_path, source_path, pause, paths }
    }

    fn conflicting_main(&self) -> Oid {
        commit(&self.repository, MAIN, &[self.base], &[(FILE, MAIN_CONTENT)], "main conflict")
    }

    fn advance_main(&self, content: &str) -> Oid {
        let main = commit(
            &self.repository,
            MAIN,
            &[self.base],
            &[(FILE, BASE_CONTENT), (OTHER, content)],
            "main",
        );
        checkout(&self.repository);
        main
    }
}

fn commit(
    repository: &Repository,
    reference: &str,
    parents: &[Oid],
    files: &[(&str, &str)],
    message: &str,
) -> Oid {
    let signature = Signature::now("Branch integration fixture", "integration@example.test")
        .expect("signature");
    commit_blob_tree(repository, Some(reference), parents, files, message, &signature)
}

fn checkout(repository: &Repository) {
    let mut options = CheckoutBuilder::new();
    options.force();
    repository.checkout_head(Some(&mut options)).expect("checkout tree");
}

fn tip(repository: &Repository, reference: &str) -> Oid {
    repository.refname_to_id(reference).expect("branch tip")
}

#[test]
fn fast_forward_moves_target_and_records_reflog_undo() {
    let fixture = Fixture::new();
    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE).expect("preview");
    assert!(preview.candidates.len() >= 2);
    let main = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("main candidate");
    assert!(main.fast_forward);
    assert_eq!(main.source_commit_count, 1);
    let outcome = fixture
        .integrate(&fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward))
        .expect("fast-forward");
    let BranchIntegrationOutcome::Applied { previous_oid, result_oid, moved_commits, .. } = outcome
    else {
        panic!("expected applied outcome")
    };
    assert_eq!(previous_oid, fixture.base.to_string());
    assert_eq!(result_oid, fixture.feature.to_string());
    assert_eq!(moved_commits, 1);
    assert_eq!(tip(&fixture.repository, MAIN), fixture.feature);
    assert_eq!(
        fs::read_to_string(Path::new(fixture.path()).join(FILE)).expect("updated file"),
        FEATURE_CONTENT
    );
}

#[test]
fn merge_creates_two_parent_commit_on_diverged_target() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let outcome = fixture
        .integrate(&fixture.request(MAIN, main, BranchIntegrationOperation::Merge))
        .expect("merge");
    let BranchIntegrationOutcome::Applied { result_oid, moved_commits, .. } = outcome else {
        panic!("expected applied outcome")
    };
    let result = fixture
        .repository
        .find_commit(Oid::from_str(&result_oid).expect("result oid"))
        .expect("result commit");
    assert_eq!(result.parent_count(), 2);
    assert_eq!(result.parent_id(0).expect("target parent"), main);
    assert_eq!(result.parent_id(1).expect("source parent"), fixture.feature);
    assert_eq!(moved_commits, 1);
    assert_eq!(result.summary(), Ok(Some("Merge branch 'feature' into main")));
    assert_eq!(tip(&fixture.repository, MAIN), result.id());
}

#[test]
fn rebase_replays_source_onto_target_without_touching_target() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let outcome = fixture
        .integrate(&fixture.request(MAIN, main, BranchIntegrationOperation::Rebase))
        .expect("rebase");
    let BranchIntegrationOutcome::Applied {
        branch_ref,
        previous_oid,
        result_oid,
        moved_commits,
        ..
    } = outcome
    else {
        panic!("expected applied outcome")
    };
    assert_eq!(branch_ref, FEATURE);
    assert_eq!(previous_oid, fixture.feature.to_string());
    assert_eq!(moved_commits, 1);
    assert_eq!(tip(&fixture.repository, MAIN), main);
    assert_eq!(tip(&fixture.repository, FEATURE).to_string(), result_oid);
    assert!(
        fixture
            .repository
            .graph_descendant_of(tip(&fixture.repository, FEATURE), main)
            .expect("descendant")
    );
}

#[test]
fn merge_conflict_keeps_index_for_the_existing_conflict_surface() {
    let fixture = Fixture::new();
    let main = fixture.conflicting_main();
    checkout(&fixture.repository);
    let outcome = fixture
        .integrate(&fixture.request(MAIN, main, BranchIntegrationOperation::Merge))
        .expect("conflict outcome");
    let BranchIntegrationOutcome::Conflicted { worktree_path, paths, .. } = outcome else {
        panic!("expected conflict outcome")
    };
    assert_eq!(worktree_path, fixture.path());
    assert_eq!(paths, vec![FILE]);
    assert_eq!(tip(&fixture.repository, MAIN), main);
    let conflicts = git_engine::get_merge_conflicts(fixture.path()).expect("conflict surface");
    assert!(!conflicts.is_empty());
    assert_eq!(conflicts.len(), paths.len());
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Merge);
    let unresolved = git_engine::continue_branch_integration_merge(
        fixture.path(),
        fixture.path(),
        &request,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(matches!(unresolved, Err(Error::Validation { .. })));
    git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        None,
        fixture.path(),
        &request,
        None,
        &[ConflictResolution {
            workdir_oid: conflicts[0].workdir_oid.clone(),
            path: FILE.to_owned(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    )
    .expect("resolve merge conflict");
    let applied = git_engine::continue_branch_integration_merge(
        fixture.path(),
        fixture.path(),
        &request,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("continue merge");
    assert!(matches!(applied, BranchIntegrationOutcome::Applied { .. }));
    assert_eq!(fixture.repository.state(), git2::RepositoryState::Clean);
    let commit =
        fixture.repository.find_commit(tip(&fixture.repository, MAIN)).expect("merged commit");
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.summary(), Ok(Some("Merge branch 'feature' into main")));
}

#[test]
fn a_failed_cleanup_after_the_ref_moved_still_reports_the_merge() {
    let fixture = Fixture::new();
    let release = commit(
        &fixture.repository,
        RELEASE,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "release conflict",
    );
    let request = fixture.request(RELEASE, release, BranchIntegrationOperation::Merge);
    let outcome = fixture.integrate(&request).expect("conflict outcome");
    let BranchIntegrationOutcome::Conflicted { worktree_path, .. } = outcome else {
        panic!("expected conflict outcome")
    };
    let conflicts = git_engine::get_merge_conflicts(&worktree_path).expect("listed conflict");
    git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        None,
        &worktree_path,
        &request,
        None,
        &[ConflictResolution {
            workdir_oid: conflicts[0].workdir_oid.clone(),
            path: FILE.to_owned(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    )
    .expect("resolve merge conflict");
    let reservation = fixture.repository.commondir().join(RESERVATION_LOCK_FILE);
    fs::remove_file(&reservation).expect("remove reservation lock");
    fs::create_dir(&reservation).expect("refuse reservations");
    let applied = git_engine::continue_branch_integration_merge(
        fixture.path(),
        &worktree_path,
        &request,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("the landed merge is reported");
    let leftover = applied.leftover().expect("the kept worktree is reported");
    assert_eq!(leftover.worktree_path, worktree_path);
    assert_ne!(tip(&fixture.repository, RELEASE), release);
}

#[test]
fn damaged_unavailable_worktree_marker_does_not_hide_healthy_merge_session() {
    let fixture = Fixture::new();
    let main = fixture.conflicting_main();
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Merge);
    let outcome = fixture.integrate(&request).expect("conflict");
    assert!(matches!(outcome, BranchIntegrationOutcome::Conflicted { .. }));

    let path = fixture.directory.path().join(DAMAGED_WORKTREE);
    let base = fixture.repository.find_commit(fixture.base).expect("base commit");
    let branch = fixture.repository.branch(DAMAGED_WORKTREE, &base, false).expect("branch");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repository.worktree(DAMAGED_WORKTREE, &path, Some(&options)).expect("worktree");
    let marker = fixture
        .repository
        .path()
        .join("worktrees")
        .join(DAMAGED_WORKTREE)
        .join(INTEGRATION_SESSION_FILE);
    fs::write(marker, DAMAGED_MARKER).expect("damaged marker");
    fs::remove_dir_all(&path).expect("remove linked worktree");

    let worktrees = git_engine::list_worktrees(fixture.path()).expect("worktrees");
    assert!(worktrees.iter().any(|tree| {
        tree.path == path.to_str().expect("worktree path") && tree.unavailable_reason.is_some()
    }));
    let sessions = git_engine::list_branch_integration_sessions(fixture.path())
        .expect("healthy session listing");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].request, request);
    assert!(sessions[0].unavailable_reason.is_none());
}

#[test]
fn active_merge_abort_preserves_unrelated_checkout_edits() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT), (OTHER, "tracked\n")],
        "main conflict",
    );
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Merge);
    let outcome = fixture.integrate(&request).expect("conflict");
    assert!(matches!(outcome, BranchIntegrationOutcome::Conflicted { .. }));
    fs::write(fixture.path.join(OTHER), "unrelated edit\n").expect("edit unrelated file");
    git_engine::abort_branch_integration_merge(fixture.path(), fixture.path(), &request)
        .expect("abort merge");
    assert_eq!(fs::read_to_string(fixture.path.join(FILE)).expect("merge path"), MAIN_CONTENT);
    assert_eq!(
        fs::read_to_string(fixture.path.join(OTHER)).expect("unrelated path"),
        "unrelated edit\n"
    );
    assert_eq!(fixture.repository.state(), git2::RepositoryState::Clean);
}

#[test]
fn rebase_conflict_uses_registered_sequencer_for_resolution() {
    let fixture = Fixture::new();
    let RebaseConflict { request, worktree_path, source_path, pause, paths } =
        fixture.start_rebase(false);
    assert_ne!(source_path, fixture.path());
    let source_repository = Repository::open(&source_path).expect("linked source repository");
    assert_eq!(
        Path::new(&pause.sequencer_path).parent().and_then(Path::parent),
        Some(source_repository.path())
    );
    assert!(!paths.is_empty());
    assert_eq!(paths, vec![FILE]);
    let sessions = git_engine::list_branch_integration_sessions(fixture.path())
        .expect("recover rebase after restart");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].request.operation, BranchIntegrationOperation::Rebase);
    assert_eq!(sessions[0].pause.as_ref(), Some(&pause));
    let metadata = git_engine::repository_metadata(fixture.path()).expect("repository metadata");
    let conflicts = git_engine::with_repository_binding(&fixture.path, &metadata, || {
        git_engine::get_branch_integration_conflicts(
            fixture.path(),
            Some(&source_path),
            &worktree_path,
            &request,
            Some(&pause),
        )
    })
    .expect("registered conflict read");
    assert_eq!(conflicts.len(), paths.len());
    let forged = git_engine::get_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        fixture.path(),
        &request,
        Some(&pause),
    );
    assert!(matches!(forged, Err(Error::Validation { .. })));
    git_engine::with_repository_binding(&fixture.path, &metadata, || {
        git_engine::resolve_branch_integration_conflicts(
            fixture.path(),
            Some(&source_path),
            &worktree_path,
            &request,
            Some(&pause),
            &[ConflictResolution {
                workdir_oid: conflicts[0].workdir_oid.clone(),
                path: FILE.to_owned(),
                choice: ConflictResolutionChoice::Theirs,
            }],
        )
    })
    .expect("resolve retained conflict");
    assert!(
        git_engine::with_repository_binding(&fixture.path, &metadata, || {
            git_engine::get_branch_integration_conflicts(
                fixture.path(),
                Some(&source_path),
                &worktree_path,
                &request,
                Some(&pause),
            )
        })
        .expect("resolved conflict read")
        .is_empty()
    );
    let outcome = git_engine::continue_branch_integration_rebase(
        fixture.path(),
        &source_path,
        &request,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("continue integration rebase");
    assert!(matches!(outcome, BranchIntegrationOutcome::Applied { .. }));
    assert!(!Path::new(&source_path).exists());
}

#[test]
fn rebase_resolution_rejects_session_replacement_after_conflict_read() {
    let fixture = Fixture::new();
    let RebaseConflict { request, worktree_path, source_path, pause, .. } =
        fixture.start_rebase(true);
    let listed =
        git_engine::list_branch_integration_sessions(fixture.path()).expect("listed session");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].request, request);
    let conflicts = git_engine::get_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &worktree_path,
        &request,
        Some(&pause),
    )
    .expect("conflicts before replacement");
    assert_eq!(conflicts.len(), 1);
    let mut replaced_pause = pause.clone();
    replaced_pause.next_step_index += 1;
    let stale_pause = git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &worktree_path,
        &request,
        Some(&replaced_pause),
        &[ConflictResolution {
            workdir_oid: conflicts[0].workdir_oid.clone(),
            path: FILE.to_owned(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    );
    assert!(matches!(stale_pause, Err(Error::Validation { .. })));
    let source_repo = Repository::open(&source_path).expect("source worktree");
    let marker_path = source_repo.path().join(INTEGRATION_SESSION_FILE);
    let mut marker: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).expect("marker bytes")).expect("marker");
    marker["request"]["targetRef"] = ALTERNATE.into();
    fs::write(&marker_path, serde_json::to_vec(&marker).expect("replacement bytes"))
        .expect("replace session marker");
    let result = git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &worktree_path,
        &request,
        Some(&pause),
        &[ConflictResolution {
            workdir_oid: conflicts[0].workdir_oid.clone(),
            path: FILE.to_owned(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(
        git_engine::get_merge_conflicts(&worktree_path).expect("untouched conflicts").len(),
        1
    );
}

// see NGG-4439
#[test]
fn a_refused_signature_keeps_the_solved_integrate_rebase() {
    let fixture = Fixture::new();
    let RebaseConflict { request, worktree_path, source_path, pause, .. } =
        fixture.start_rebase(false);
    let signer = fixture.directory.path().join("fake-gpg");
    let script = include_str!("fixtures/fake_signer.sh");
    let refusal = "#!/bin/sh\n[ -e \"$0.refuse\" ] && exit 1\n";
    fs::write(&signer, script.replacen("#!/bin/sh\n", refusal, 1)).expect("signer");
    fs::set_permissions(&signer, std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .expect("executable");
    let refuse = fixture.directory.path().join("fake-gpg.refuse");
    fs::write(&refuse, "").expect("refuse");
    let mut config = fixture.repository.config().expect("config");
    config.set_str("user.signingkey", "fixture-key").expect("key");
    config.set_str("gpg.program", signer.to_str().expect("program path")).expect("program");
    config.set_bool("commit.gpgsign", true).expect("signing");
    let conflicts = git_engine::get_merge_conflicts(&worktree_path).expect("conflicts");
    git_engine::resolve_merge_conflicts(
        &worktree_path,
        &[ConflictResolution {
            workdir_oid: conflicts[0].workdir_oid.clone(),
            path: FILE.to_owned(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    )
    .expect("resolve");
    let proceed = || {
        git_engine::continue_branch_integration_rebase(
            fixture.path(),
            &source_path,
            &request,
            pause.clone(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
    };

    let refused = proceed();

    assert!(matches!(refused, Err(Error::Commit { .. })), "{refused:?}");
    fs::remove_file(refuse).expect("allow");
    let outcome = proceed().expect("continue signs");
    assert!(matches!(outcome, BranchIntegrationOutcome::Applied { .. }), "{outcome:?}");
}

#[test]
fn interrupted_rebase_continue_cleans_session_refs_before_pruning() {
    let fixture = Fixture::new();
    let RebaseConflict { request, source_path, pause, .. } = fixture.start_rebase(false);
    let source_repo = Repository::open(&source_path).expect("source worktree");
    let sequencer = Repository::open(&pause.sequencer_path).expect("sequencer");
    let session_path = sequencer.path().join(REBASE_SESSION_FILE);
    let mut session: serde_json::Value =
        serde_json::from_slice(&fs::read(&session_path).expect("session file"))
            .expect("session value");
    session["phase"] = "Applying".into();
    fs::write(&session_path, serde_json::to_vec(&session).expect("session bytes"))
        .expect("interrupted session");
    let sequencer_name = Path::new(&pause.sequencer_path)
        .file_name()
        .expect("sequencer name")
        .to_str()
        .expect("utf8 sequencer name");
    let original_ref = format!("refs/ngg/rebase/{sequencer_name}/original");
    let result_ref = format!("refs/ngg/rebase/{sequencer_name}/result");
    source_repo
        .reference(&original_ref, fixture.feature, true, "recovery original")
        .expect("original recovery ref");
    source_repo
        .reference(&result_ref, fixture.feature, true, "recovery result")
        .expect("result recovery ref");
    let recoveries = git_engine::list_rebase_recoveries(&source_path).expect("registered recovery");
    assert_eq!(recoveries.entries.len(), 1);
    drop(sequencer);
    drop(source_repo);

    git_engine::continue_branch_integration_rebase(
        fixture.path(),
        &source_path,
        &request,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("interrupted pick must fail");
    assert!(!Path::new(&source_path).exists());
    assert!(matches!(fixture.repository.find_reference(&original_ref),
        Err(error) if error.code() == git2::ErrorCode::NotFound));
    assert!(matches!(fixture.repository.find_reference(&result_ref),
        Err(error) if error.code() == git2::ErrorCode::NotFound));
    let recoveries =
        git_engine::list_rebase_recoveries(fixture.path()).expect("cleaned recoveries");
    assert_eq!(recoveries.entries.len(), 0);
    assert_eq!(tip(&fixture.repository, FEATURE), fixture.feature);
}

#[test]
fn active_source_rebase_conflict_can_abort_without_pruning_checkout() {
    let fixture = Fixture::new();
    let RebaseConflict { request, source_path, pause, .. } = fixture.start_rebase(true);
    git_engine::abort_branch_integration_rebase(
        fixture.path(),
        &source_path,
        &request,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("abort active source rebase");
    assert!(fixture.path.exists());
    assert_eq!(tip(&fixture.repository, FEATURE), fixture.feature);
}

#[test]
fn dirty_target_and_other_worktree_checkout_are_typed_refusals() {
    let fixture = Fixture::new();
    fs::write(Path::new(fixture.path()).join(FILE), "dirty\n").expect("dirty file");
    let request = fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward);
    let error = fixture.integrate(&request).expect_err("dirty target must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::DirtyTarget { .. } }
    ));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.base);
    checkout(&fixture.repository);
    commit(&fixture.repository, ALTERNATE, &[fixture.base], &[(FILE, BASE_CONTENT)], "alternate");
    let alternate_path = fixture.directory.path().join("other-worktree");
    let alternate = fixture.repository.find_reference(ALTERNATE).expect("alternate reference");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&alternate));
    fixture
        .repository
        .worktree("alternate", &alternate_path, Some(&options))
        .expect("other worktree");
    let request = fixture.request(
        ALTERNATE,
        tip(&fixture.repository, ALTERNATE),
        BranchIntegrationOperation::Merge,
    );
    let error = fixture.integrate(&request).expect_err("other checkout must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::CheckedOutElsewhere { .. } }
    ));
}

#[test]
fn locked_target_refuses_and_restores_the_checkout() {
    let fixture = Fixture::new();
    let lock = fixture.repository.path().join("refs/heads/main.lock");
    fs::write(&lock, "held").expect("lock target branch");
    let request = fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward);
    let error = fixture.integrate(&request).expect_err("locked target must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::Locked { .. } }
    ));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.base);
    let index = fixture.repository.index().expect("index after rollback");
    let staged = index.get_path(Path::new(FILE), 0).expect("restored index entry");
    let base_commit = fixture.repository.find_commit(fixture.base).expect("base commit");
    let base_tree = base_commit.tree().expect("base tree");
    let original = base_tree.get_path(Path::new(FILE)).expect("base file");
    assert_eq!(staged.id, original.id());
    assert_eq!(
        fs::read_to_string(Path::new(fixture.path()).join(FILE)).expect("restored file"),
        BASE_CONTENT
    );
}

const SCRATCH: &str = "scratch.txt";
const ADDED: &str = "added.txt";
const ADDITION: &str = "refs/heads/addition";
const NESTED_DIRECTORY: &str = "docs";
const NESTED_FILE: &str = "docs/guide.txt";
const NESTED_BASENAME: &str = "guide.txt";

fn main_candidate_reason(fixture: &Fixture) -> Option<BranchIntegrationBlockReason> {
    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE).expect("preview");
    let mut candidates: Vec<_> =
        preview.candidates.into_iter().filter(|candidate| candidate.target_ref == MAIN).collect();
    assert_eq!(candidates.len(), 1);
    candidates.remove(0).blocked_reason
}

fn dirty_target_paths(error: Error) -> (Vec<String>, usize) {
    match error {
        Error::BranchIntegration {
            reason: BranchIntegrationRejection::DirtyTarget { paths, omitted },
        } => (paths, omitted),
        other => panic!("expected dirty target refusal, got {other:?}"),
    }
}

#[test]
fn unrelated_modified_file_does_not_block_a_clean_merge() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    fs::write(fixture.path.join(OTHER), "locally edited\n").expect("modified tracked file");
    let outcome = fixture
        .integrate(&fixture.request(MAIN, main, BranchIntegrationOperation::Merge))
        .expect("merge past an unrelated modified file");
    assert!(matches!(outcome, BranchIntegrationOutcome::Applied { .. }));
    assert_eq!(
        fs::read_to_string(fixture.path.join(OTHER)).expect("edited file"),
        "locally edited\n"
    );
    assert_eq!(fs::read_to_string(fixture.path.join(FILE)).expect("merged file"), FEATURE_CONTENT);
}

#[test]
fn overlapping_modified_file_is_refused_with_a_repository_relative_path() {
    let fixture = Fixture::new();
    fs::write(fixture.path.join(FILE), "dirty\n").expect("modified file");
    fs::write(fixture.path.join(SCRATCH), "unrelated\n").expect("untracked file");
    let reason = main_candidate_reason(&fixture);
    assert_eq!(
        reason,
        Some(BranchIntegrationBlockReason::DirtyTarget {
            paths: vec![FILE.to_owned()],
            omitted: 0,
        })
    );
    let error = fixture
        .integrate(&fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward))
        .expect_err("overlapping dirty file must refuse");
    let (paths, omitted) = dirty_target_paths(error);
    assert_eq!(paths, vec![FILE.to_owned()]);
    assert_eq!(omitted, 0);
    assert!(paths.iter().all(|path| !Path::new(path).is_absolute()));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.base);
}

#[test]
fn overlapping_untracked_file_is_refused() {
    let fixture = Fixture::new();
    let addition = commit(
        &fixture.repository,
        ADDITION,
        &[fixture.base],
        &[(FILE, BASE_CONTENT), (ADDED, "added\n")],
        "addition",
    );
    fs::write(fixture.path.join(ADDED), "local\n").expect("untracked overlap");
    let request = BranchIntegrationRequest {
        source_ref: ADDITION.to_owned(),
        target_ref: MAIN.to_owned(),
        expected_source_oid: addition.to_string(),
        expected_target_oid: fixture.base.to_string(),
        operation: BranchIntegrationOperation::FastForward,
    };
    let error = fixture.integrate(&request).expect_err("untracked overlap must refuse");
    assert_eq!(dirty_target_paths(error), (vec![ADDED.to_owned()], 0));
    assert_eq!(fs::read_to_string(fixture.path.join(ADDED)).expect("kept"), "local\n");
}

#[test]
fn untracked_directory_containing_an_incoming_file_is_refused() {
    let fixture = Fixture::new();
    let base = fixture.repository.find_commit(fixture.base).expect("base commit");
    let base_tree = base.tree().expect("base tree");
    let nested_blob = fixture.repository.blob(b"guide\n").expect("nested blob");
    let mut nested = fixture.repository.treebuilder(None).expect("nested tree builder");
    nested.insert(NESTED_BASENAME, nested_blob, 0o100644).expect("nested entry");
    let nested_oid = nested.write().expect("nested tree");
    let mut root = fixture.repository.treebuilder(Some(&base_tree)).expect("root tree builder");
    root.insert(NESTED_DIRECTORY, nested_oid, 0o040000).expect("directory entry");
    let tree = fixture.repository.find_tree(root.write().expect("root tree")).expect("tree");
    let signature = Signature::now("Branch integration fixture", "integration@example.test")
        .expect("signature");
    let addition = fixture
        .repository
        .commit(Some(ADDITION), &signature, &signature, "nested addition", &tree, &[&base])
        .expect("nested addition");
    fs::create_dir_all(fixture.path.join(NESTED_DIRECTORY)).expect("directory");
    fs::write(fixture.path.join(NESTED_FILE), "local guide\n").expect("nested untracked");
    let request = BranchIntegrationRequest {
        source_ref: ADDITION.to_owned(),
        target_ref: MAIN.to_owned(),
        expected_source_oid: addition.to_string(),
        expected_target_oid: fixture.base.to_string(),
        operation: BranchIntegrationOperation::FastForward,
    };
    let error = fixture.integrate(&request).expect_err("nested overlap must refuse");
    assert_eq!(dirty_target_paths(error), (vec![NESTED_FILE.to_owned()], 0));
}

#[test]
fn locked_target_keeps_unrelated_local_edits() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    fs::write(fixture.path.join(OTHER), "local edit\n").expect("unrelated local edit");
    fs::write(fixture.repository.path().join("refs/heads/main.lock"), "held").expect("lock");
    let error = fixture
        .integrate(&fixture.request(MAIN, main, BranchIntegrationOperation::Merge))
        .expect_err("locked target must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::Locked { .. } }
    ));
    let read = |path: &str| fs::read_to_string(fixture.path.join(path)).expect("working file");
    assert_eq!(read(FILE), BASE_CONTENT);
    assert_eq!(read(OTHER), "local edit\n");
}

#[test]
fn fast_forward_of_the_checked_out_target_runs_the_configured_smudge_filter() {
    let fixture = Fixture::new();
    let mut config = fixture.repository.config().expect("config");
    config.set_str("filter.upper.smudge", "tr '[:lower:]' '[:upper:]'").expect("smudge");
    config.set_str("filter.upper.clean", "tr '[:upper:]' '[:lower:]'").expect("clean");
    let info = fixture.repository.path().join("info");
    std::fs::create_dir_all(&info).expect("info directory");
    std::fs::write(info.join("attributes"), "*.txt filter=upper\n").expect("attributes");
    fixture
        .integrate(&fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward))
        .expect("fast-forward");
    assert_eq!(tip(&fixture.repository, MAIN), fixture.feature);
    let content = std::fs::read_to_string(fixture.path.join(FILE)).expect("checked out file");
    assert_eq!(content, FEATURE_CONTENT.to_uppercase());
}

#[test]
fn a_filtered_change_on_the_target_only_does_not_refuse_a_text_conflict() {
    const ASSET: &str = "asset.bin";
    let fixture = Fixture::new();
    let repository = &fixture.repository;
    let mut config = repository.config().expect("config");
    config.set_str("filter.upper.smudge", "tr '[:lower:]' '[:upper:]'").expect("smudge");
    config.set_str("filter.upper.clean", "tr '[:upper:]' '[:lower:]'").expect("clean");
    let info = repository.path().join("info");
    std::fs::create_dir_all(&info).expect("info directory");
    std::fs::write(info.join("attributes"), "*.bin filter=upper\n").expect("attributes");
    let base_files = [(FILE, BASE_CONTENT), (ASSET, "one\n")];
    let shared = commit(repository, MAIN, &[fixture.base], &base_files, "shared");
    let feature_files = [(FILE, FEATURE_CONTENT), (ASSET, "one\n")];
    let parents = [fixture.feature, shared];
    let feature = commit(repository, FEATURE, &parents, &feature_files, "feature");
    let main_files = [(FILE, "main\n"), (ASSET, "two\n")];
    let main = commit(repository, MAIN, &[shared], &main_files, "main");
    checkout(repository);
    let request = BranchIntegrationRequest {
        expected_source_oid: feature.to_string(),
        ..fixture.request(MAIN, main, BranchIntegrationOperation::Merge)
    };
    let outcome = fixture.integrate(&request).expect("merge with a text conflict");
    assert!(matches!(outcome, BranchIntegrationOutcome::Conflicted { .. }), "{outcome:?}");
    let asset = std::fs::read_to_string(fixture.path.join(ASSET)).expect("target asset");
    assert_eq!(asset, "two\n");
}

#[test]
fn a_stopped_integration_records_the_files_without_conflict_too() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT), (OTHER, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);

    fixture
        .integrate(&fixture.request(MAIN, main, BranchIntegrationOperation::Merge))
        .expect("conflict outcome");

    let recorded = fixture.repository.revparse_single("AUTO_MERGE").unwrap().peel_to_tree();
    assert!(recorded.unwrap().get_name(OTHER).is_some());
}

#[test]
fn a_conflicting_merge_runs_the_filter_program_and_a_failing_one_keeps_everything() {
    const ASSET: &str = "asset.bin";
    for fails in [false, true] {
        let fixture = Fixture::new();
        let repository = &fixture.repository;
        let feature_files = [(FILE, FEATURE_CONTENT), (ASSET, "one\n")];
        let feature = commit(repository, FEATURE, &[fixture.feature], &feature_files, "asset");
        let main = fixture.conflicting_main();
        checkout(repository);
        test_support::configure_upper_filter(repository, "*.bin");
        if fails {
            test_support::break_upper_filter(repository);
        }
        let request = BranchIntegrationRequest {
            expected_source_oid: feature.to_string(),
            ..fixture.request(MAIN, main, BranchIntegrationOperation::Merge)
        };

        let outcome = fixture.integrate(&request);

        assert_eq!(tip(repository, MAIN), main);
        if fails {
            let failed = outcome.expect_err("failing filter");
            assert!(failed.to_string().contains("filter 'upper'"), "{failed}");
            assert_eq!(repository.state(), git2::RepositoryState::Clean);
            assert!(!repository.index().expect("index").has_conflicts());
            assert_eq!(fs::read_to_string(fixture.path.join(FILE)).expect("file"), MAIN_CONTENT);
            assert!(!fixture.path.join(ASSET).exists());
        } else {
            let outcome = outcome.expect("conflict outcome");
            assert!(matches!(outcome, BranchIntegrationOutcome::Conflicted { .. }));
            let asset = fs::read_to_string(fixture.path.join(ASSET)).expect("asset");
            assert_eq!(asset, "ONE\n");
        }
    }
}

#[test]
fn a_rebase_runs_the_filter_program_and_a_failing_one_keeps_the_checkout() {
    const ASSET: &str = "asset.bin";
    for fails in [false, true] {
        let fixture = Fixture::new();
        let repository = &fixture.repository;
        let main_files = [(FILE, MAIN_CONTENT), (ASSET, "one\n")];
        let main = commit(repository, MAIN, &[fixture.base], &main_files, "main");
        test_support::configure_upper_filter(repository, "*.bin");
        let RebaseConflict { request, worktree_path, source_path, pause, .. } =
            fixture.rebase_onto(main, true);
        let conflicts = git_engine::get_branch_integration_conflicts(
            fixture.path(),
            Some(&source_path),
            &worktree_path,
            &request,
            Some(&pause),
        )
        .expect("conflicts");
        git_engine::resolve_branch_integration_conflicts(
            fixture.path(),
            Some(&source_path),
            &worktree_path,
            &request,
            Some(&pause),
            &[ConflictResolution {
                workdir_oid: conflicts[0].workdir_oid.clone(),
                path: FILE.to_owned(),
                choice: ConflictResolutionChoice::Theirs,
            }],
        )
        .expect("resolve");
        if fails {
            test_support::break_upper_filter(repository);
        }

        let outcome = git_engine::continue_branch_integration_rebase(
            fixture.path(),
            &source_path,
            &request,
            pause,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        );

        if fails {
            let failed = outcome.expect_err("failing filter");
            assert!(failed.to_string().contains("filter 'upper'"), "{failed}");
            assert_eq!(tip(repository, FEATURE), fixture.feature);
            assert_eq!(tip(repository, MAIN), main);
            let file = fs::read_to_string(fixture.path.join(FILE)).expect("file");
            assert_eq!(file, FEATURE_CONTENT);
            assert!(!fixture.path.join(ASSET).exists());
            let mut index = repository.index().expect("index");
            index.read(true).expect("reread");
            assert!(index.get_path(Path::new(ASSET), 0).is_none());
        } else {
            assert!(matches!(outcome, Ok(BranchIntegrationOutcome::Applied { .. })), "{outcome:?}");
            let asset = fs::read_to_string(fixture.path.join(ASSET)).expect("asset");
            assert_eq!(asset, "ONE\n");
        }
    }
}

#[test]
fn a_filtered_file_in_the_private_clone_offers_only_the_sides() {
    for (configured_before, configured_later) in [(true, false), (false, true), (false, false)] {
        let fixture = Fixture::new();
        let repository = &fixture.repository;
        let main = fixture.conflicting_main();
        let info = repository.path().join("info");
        fs::create_dir_all(&info).expect("info directory");
        fs::write(info.join("attributes"), format!("{FILE} filter=upper\n")).expect("attributes");
        if configured_before {
            test_support::configure_upper_filter(repository, FILE);
        }
        let RebaseConflict { request, worktree_path, source_path, pause, .. } =
            fixture.rebase_onto(main, true);
        if configured_later {
            test_support::configure_upper_filter(repository, FILE);
        }
        let conflicts = git_engine::get_branch_integration_conflicts(
            fixture.path(),
            Some(&source_path),
            &worktree_path,
            &request,
            Some(&pause),
        )
        .expect("conflicts");
        let resolve = |choice| {
            git_engine::resolve_branch_integration_conflicts(
                fixture.path(),
                Some(&source_path),
                &worktree_path,
                &request,
                Some(&pause),
                &[ConflictResolution {
                    workdir_oid: conflicts[0].workdir_oid.clone(),
                    path: FILE.to_owned(),
                    choice,
                }],
            )
        };
        let typed = ConflictResolutionChoice::Merged { content: b"TYPED BY HAND\n".to_vec() };
        if configured_later {
            let refused = resolve(ConflictResolutionChoice::Theirs).expect_err("no settings");
            assert!(refused.to_string().contains("filter 'upper'"), "{refused}");
            continue;
        }
        if configured_before {
            assert!(conflicts[0].editor.is_none(), "{conflicts:?}");
            let marked = git_engine::stage_file(&worktree_path, FILE).expect_err("edited form");
            assert!(marked.to_string().contains("filter 'upper'"), "{marked}");
            let refused = resolve(typed).expect_err("merged text");
            assert!(refused.to_string().contains("filter 'upper'"), "{refused}");
            resolve(ConflictResolutionChoice::Theirs).expect("theirs");
        } else {
            resolve(typed).expect("merged text");
        }
        let proceed = || {
            git_engine::continue_branch_integration_rebase(
                fixture.path(),
                &source_path,
                &request,
                pause.clone(),
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                git_engine::StructuralPolicy::Enabled,
            )
        };
        if configured_before {
            let file = Path::new(&worktree_path).join(FILE);
            fs::write(&file, "edited\n").expect("unstaged edit");
            let refused = proceed().expect_err("unstaged edit");
            assert!(refused.to_string().contains(FILE), "{refused}");
            fs::write(&file, "FEATURE\n").expect("undo the edit");
        }
        proceed().expect("continue");
        let tree = repository.find_commit(tip(repository, FEATURE)).expect("tip").tree();
        let entry = tree.expect("tree").get_path(Path::new(FILE)).expect("file");
        let blob = repository.find_blob(entry.id()).expect("blob");
        let stored: &[u8] =
            if configured_before { FEATURE_CONTENT.as_bytes() } else { b"TYPED BY HAND\n" };
        assert_eq!(blob.content(), stored);
    }
}

#[test]
fn a_filter_with_new_output_on_every_run_finishes_a_conflicted_rebase() {
    let fixture = Fixture::new();
    let repository = &fixture.repository;
    let main = fixture.conflicting_main();
    test_support::configure_upper_filter(repository, FILE);
    let mut config = repository.config().expect("config");
    let salted = "tr A-Z a-z; echo nonce $(od -An -N8 -tx1 /dev/urandom)";
    config.set_str("filter.upper.clean", salted).expect("clean");
    config.set_str("filter.upper.smudge", "grep -v '^nonce' | tr a-z A-Z").expect("smudge");
    let RebaseConflict { request, worktree_path, source_path, pause, .. } =
        fixture.rebase_onto(main, true);
    let conflicts = git_engine::get_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &worktree_path,
        &request,
        Some(&pause),
    )
    .expect("conflicts");
    git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &worktree_path,
        &request,
        Some(&pause),
        &[ConflictResolution {
            workdir_oid: conflicts[0].workdir_oid.clone(),
            path: FILE.to_owned(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    )
    .expect("theirs");
    date_index_after_its_files(&Repository::open(&worktree_path).expect("clone"));

    git_engine::continue_branch_integration_rebase(
        fixture.path(),
        &source_path,
        &request,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("continue");

    let tree = repository.find_commit(tip(repository, FEATURE)).expect("tip").tree();
    let entry = tree.expect("tree").get_path(Path::new(FILE)).expect("file");
    let blob = repository.find_blob(entry.id()).expect("blob");
    assert!(blob.content().starts_with(FEATURE_CONTENT.as_bytes()));
}

fn date_index_after_its_files(repository: &Repository) {
    let index =
        fs::File::options().write(true).open(repository.path().join("index")).expect("index file");
    index.set_modified(SystemTime::now() + INDEX_DATE_LEAD).expect("index date");
}

#[test]
fn lfs_content_stored_in_the_private_clone_outlives_it() {
    const ASSET: &str = "asset.bin";
    let mut fixture = Fixture::new();
    let repository = &fixture.repository;
    let feature_files = [(FILE, FEATURE_CONTENT), (ASSET, "feature asset\n")];
    let feature = commit(repository, FEATURE, &[fixture.feature], &feature_files, "asset");
    repository.set_head_detached(fixture.base).expect("neither side checked out");
    checkout(repository);
    let main_files = [(FILE, BASE_CONTENT), (ASSET, "main asset\n")];
    let main = commit(repository, MAIN, &[fixture.base], &main_files, "main asset");
    let info = repository.path().join("info");
    fs::create_dir_all(&info).expect("info directory");
    fs::write(info.join("attributes"), "*.bin filter=lfs\n").expect("attributes");
    let mut config = repository.config().expect("config");
    config.set_str("filter.lfs.clean", "git-lfs clean -- %f").expect("clean");
    config.set_str("filter.lfs.smudge", "git-lfs smudge -- %f").expect("smudge");
    config.set_bool("filter.lfs.required", true).expect("required");
    fixture.feature = feature;
    let repository = &fixture.repository;

    let RebaseConflict { request, worktree_path, source_path, pause, .. } =
        fixture.rebase_onto(main, false);
    let conflicts = git_engine::get_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &worktree_path,
        &request,
        Some(&pause),
    )
    .expect("conflicts");
    git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &worktree_path,
        &request,
        Some(&pause),
        &[ConflictResolution {
            workdir_oid: conflicts[0].workdir_oid.clone(),
            path: ASSET.to_owned(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    )
    .expect("theirs");
    git_engine::continue_branch_integration_rebase(
        fixture.path(),
        &source_path,
        &request,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("continue");

    assert!(!Path::new(&worktree_path).exists(), "the private clone is gone");
    let tree = repository.find_commit(tip(repository, FEATURE)).expect("tip").tree();
    let entry = tree.expect("tree").get_path(Path::new(ASSET)).expect("asset");
    let pointer = repository.find_blob(entry.id()).expect("blob");
    let pointer = String::from_utf8(pointer.content().to_vec()).expect("pointer text");
    let oid = pointer.lines().find_map(|line| line.strip_prefix("oid sha256:")).expect("oid");
    let object = repository.path().join("lfs/objects").join(&oid[0..2]).join(&oid[2..4]).join(oid);
    assert_eq!(fs::read(object).expect("stored object"), b"feature asset\n");
}
