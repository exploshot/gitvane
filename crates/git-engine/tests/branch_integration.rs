use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::{ffi::CString, io::Write, os::unix::ffi::OsStrExt, sync::mpsc, time::Duration};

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
const FILE: &str = "file.txt";
const INTEGRATION_REFLOG: &str = "gitvane: branch integration";
const LEGACY_INTEGRATION_REFLOG: &str = "GitVane branch integration [NGG-366]";
const PULL_REBASE_REFLOG: &str = "pull --rebase (finish): refs/heads/feature onto main";
const TICKET_ID_MARKER: &str = "NGG-";
const OTHER: &str = "other.txt";
const BASE_CONTENT: &str = "base\n";
const FEATURE_CONTENT: &str = "feature\n";
const MAIN_CONTENT: &str = "main\n";
const SHARED_HISTORY_COMMITS: usize = 200_000;
const REBASE_SESSION_FILE: &str = "ngg-rebase-session.json";
const INTEGRATION_SESSION_FILE: &str = "gitvane-branch-integration.json";
const DAMAGED_WORKTREE: &str = "damaged-integration";
const DAMAGED_MARKER: &str = "{damaged";
#[cfg(unix)]
const OVERSIZED_SESSION_BYTES: usize = 16 * 1024 + 1;
#[cfg(unix)]
const SESSION_READ_DEADLINE: Duration = Duration::from_secs(5);
#[cfg(unix)]
const SESSION_TOO_LARGE: &str = "branch integration session exceeds its bound";
#[cfg(unix)]
const FIFO_PERMISSIONS: libc::mode_t = 0o600;
const MAX_MERGE_HEAD_BYTES: usize = 64 * 1024;
const OVERSIZED_MERGE_HEAD_BYTES: usize = MAX_MERGE_HEAD_BYTES + 1;
const STRUCTURAL_CORPUS: &str = "tests/fixtures/stack_restack_source/rs_adjacent_functions";
const STRUCTURAL_FILE: &str = "sample.rs";
const STRUCTURAL_ROOT: &str = "refs/heads/structural-root";

#[cfg(unix)]
#[test]
fn branch_integration_session_stops_reading_a_growing_marker_at_its_bound() {
    let fixture = Fixture::new();
    let marker = fixture.repository.path().join(INTEGRATION_SESSION_FILE);
    let path = CString::new(marker.as_os_str().as_bytes()).expect("marker path");
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), FIFO_PERMISSIONS) }, 0);
    let guard = fs::OpenOptions::new().read(true).write(true).open(&marker).expect("fifo guard");
    let (close_tx, close_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let writer_marker = marker.clone();
    let writer = std::thread::spawn(move || {
        let mut pipe = fs::OpenOptions::new().write(true).open(writer_marker).expect("fifo writer");
        pipe.write_all(&vec![b' '; OVERSIZED_SESSION_BYTES]).expect("marker bytes");
        close_rx.recv().expect("close signal");
    });
    let repository_path = fixture.path().to_owned();
    let reader = std::thread::spawn(move || {
        result_tx
            .send(git_engine::list_branch_integration_sessions(&repository_path))
            .expect("reader result");
    });

    let early_result = result_rx.recv_timeout(SESSION_READ_DEADLINE);
    close_tx.send(()).expect("close writer");
    drop(guard);
    writer.join().expect("writer thread");
    reader.join().expect("reader thread");
    let result = early_result.expect("reader must stop before the writer closes");
    assert!(matches!(
        result,
        Err(Error::Validation { reason }) if reason == SESSION_TOO_LARGE
    ));
}

struct Fixture {
    directory: TempDir,
    path: PathBuf,
    repository: Repository,
    base: Oid,
    feature: Oid,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repo");
        let repository = Repository::init(&path).expect("initialize repository");
        let mut config = repository.config().expect("config");
        config.set_str("user.name", "Branch integration fixture").expect("name");
        config.set_str("user.email", "integration@example.test").expect("email");
        drop(config);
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
    let mut builder = repository.treebuilder(None).expect("tree builder");
    for (path, contents) in files {
        let blob = repository.blob(contents.as_bytes()).expect("blob");
        builder.insert(path, blob, 0o100644).expect("tree entry");
    }
    let tree = repository.find_tree(builder.write().expect("write tree")).expect("tree");
    let parent_commits =
        parents.iter().map(|oid| repository.find_commit(*oid).expect("parent")).collect::<Vec<_>>();
    let signature = Signature::now("Branch integration fixture", "integration@example.test")
        .expect("signature");
    repository
        .commit(
            Some(reference),
            &signature,
            &signature,
            message,
            &tree,
            &parent_commits.iter().collect::<Vec<_>>(),
        )
        .expect("commit")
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
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("fast-forward");
    let BranchIntegrationOutcome::Applied {
        previous_oid, result_oid, moved_commits, undo_ref, ..
    } = outcome
    else {
        panic!("expected applied outcome")
    };
    assert_eq!(previous_oid, fixture.base.to_string());
    assert_eq!(result_oid, fixture.feature.to_string());
    assert_eq!(moved_commits, 1);
    assert_eq!(undo_ref, format!("{MAIN}@{{1}}"));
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
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Merge),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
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
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Rebase),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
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
    let undone = git_engine::undo_branch_integration(
        fixture.path(),
        FEATURE,
        &result_oid,
        &fixture.feature.to_string(),
    )
    .expect("undo drag rebase");
    assert!(matches!(undone, BranchIntegrationOutcome::Undone { .. }));
    assert_eq!(tip(&fixture.repository, FEATURE), fixture.feature);
}

#[test]
fn merge_conflict_keeps_index_for_the_existing_conflict_surface() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Merge),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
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
        &[ConflictResolution { path: FILE.to_owned(), choice: ConflictResolutionChoice::Theirs }],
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
fn branch_integration_respects_structural_policy() {
    let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS);
    let expected = fs::read(corpus.join("expected.rs")).expect("expected merge");
    for operation in [BranchIntegrationOperation::Merge, BranchIntegrationOperation::Rebase] {
        for policy in
            [git_engine::StructuralPolicy::Enabled, git_engine::StructuralPolicy::Disabled]
        {
            let (directory, repository, main, feature) = structural_fixture();
            let path = directory.path().join("repository");
            let request = BranchIntegrationRequest {
                source_ref: FEATURE.to_owned(),
                target_ref: MAIN.to_owned(),
                expected_source_oid: feature.to_string(),
                expected_target_oid: main.to_string(),
                operation,
            };
            let outcome = git_engine::integrate_branches(
                path.to_str().expect("repository path"),
                &request,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                policy,
            )
            .expect("integration outcome");
            match policy {
                git_engine::StructuralPolicy::Enabled => {
                    let BranchIntegrationOutcome::Applied { result_oid, .. } = outcome else {
                        panic!("expected structural integration")
                    };
                    let commit = repository
                        .find_commit(Oid::from_str(&result_oid).expect("result oid"))
                        .expect("merge commit");
                    let tree = commit.tree().expect("merge tree");
                    let entry = tree.get_name(STRUCTURAL_FILE).expect("structural file");
                    let blob = repository.find_blob(entry.id()).expect("structural blob");
                    assert_eq!(blob.content(), expected);
                    let integrated = match operation {
                        BranchIntegrationOperation::Merge => MAIN,
                        BranchIntegrationOperation::Rebase => FEATURE,
                        BranchIntegrationOperation::FastForward => panic!("unexpected operation"),
                    };
                    assert_eq!(tip(&repository, integrated).to_string(), result_oid);
                }
                git_engine::StructuralPolicy::Disabled => {
                    assert!(matches!(
                        outcome,
                        BranchIntegrationOutcome::Conflicted { paths, .. }
                            if paths == vec![STRUCTURAL_FILE.to_owned()]
                    ));
                    assert_eq!(tip(&repository, MAIN), main);
                    assert_eq!(tip(&repository, FEATURE), feature);
                }
            }
        }
    }
}

fn structural_fixture() -> (TempDir, Repository, Oid, Oid) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    let mut config = repository.config().expect("config");
    config.set_str("user.name", "Integration fixture").expect("name");
    config.set_str("user.email", "integration@example.test").expect("email");
    drop(config);
    let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS);
    let content = |name: &str| {
        fs::read_to_string(corpus.join(format!("{name}.rs"))).expect("structural corpus")
    };
    let root =
        commit(&repository, STRUCTURAL_ROOT, &[], &[(STRUCTURAL_FILE, &content("base"))], "root");
    let main = commit(&repository, MAIN, &[root], &[(STRUCTURAL_FILE, &content("ours"))], "main");
    let feature =
        commit(&repository, FEATURE, &[root], &[(STRUCTURAL_FILE, &content("theirs"))], "feature");
    repository.set_head(MAIN).expect("main checkout");
    checkout(&repository);
    (directory, repository, main, feature)
}

#[test]
fn native_rebase_respects_structural_policy() {
    let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS);
    let expected = fs::read(corpus.join("expected.rs")).expect("expected merge");
    for policy in [git_engine::StructuralPolicy::Enabled, git_engine::StructuralPolicy::Disabled] {
        let (directory, repository, main, feature) = structural_fixture();
        repository.set_head(FEATURE).expect("feature checkout");
        checkout(&repository);
        let outcome = git_engine::run_native_rebase(
            directory.path().join("repository").to_str().expect("repository path"),
            &main.to_string(),
            &feature.to_string(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            policy,
        );
        match policy {
            git_engine::StructuralPolicy::Enabled => {
                let execution = outcome.expect("structural native rebase");
                let commit = repository
                    .find_commit(Oid::from_str(&execution.sequencer_head_oid).expect("result oid"))
                    .expect("rebased commit");
                let tree = commit.tree().expect("rebased tree");
                let entry = tree.get_name(STRUCTURAL_FILE).expect("structural file");
                let blob = repository.find_blob(entry.id()).expect("structural blob");
                assert_eq!(blob.content(), expected);
            }
            git_engine::StructuralPolicy::Disabled => {
                assert!(
                    matches!(outcome, Err(Error::RebaseConflict { paths, .. }) if paths == vec![STRUCTURAL_FILE.to_owned()])
                );
                assert_eq!(tip(&repository, FEATURE), feature);
            }
        }
    }
}

#[test]
fn merge_continue_rejects_oversized_merge_head() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Merge);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict outcome");
    assert!(matches!(outcome, BranchIntegrationOutcome::Conflicted { .. }));
    fs::write(fixture.repository.path().join("MERGE_HEAD"), vec![b'x'; OVERSIZED_MERGE_HEAD_BYTES])
        .expect("oversized merge head");

    let result = git_engine::continue_branch_integration_merge(
        fixture.path(),
        fixture.path(),
        &request,
        git_engine::StructuralPolicy::Enabled,
    );

    assert!(matches!(
        result,
        Err(Error::OutputLimitExceeded { operation: "branch_integration", limit })
            if limit == MAX_MERGE_HEAD_BYTES
    ));
}

#[test]
fn active_merge_abort_restores_target_checkout() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Merge);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
    assert!(matches!(outcome, BranchIntegrationOutcome::Conflicted { .. }));
    let sessions = git_engine::list_branch_integration_sessions(fixture.path())
        .expect("recover merge after restart");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].request, request);
    git_engine::abort_branch_integration_merge(fixture.path(), fixture.path(), &request)
        .expect("abort merge");
    assert_eq!(fixture.repository.state(), git2::RepositoryState::Clean);
    assert_eq!(tip(&fixture.repository, MAIN), main);
    assert_eq!(fs::read_to_string(fixture.path.join(FILE)).expect("restored file"), MAIN_CONTENT);
}

#[test]
fn damaged_unavailable_worktree_marker_does_not_hide_healthy_merge_session() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Merge);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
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
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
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
fn temporary_merge_continue_prunes_worktree() {
    let fixture = Fixture::new();
    let alternate = commit(
        &fixture.repository,
        ALTERNATE,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "alternate conflict",
    );
    let request = fixture.request(ALTERNATE, alternate, BranchIntegrationOperation::Merge);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
    let BranchIntegrationOutcome::Conflicted { worktree_path, paths, .. } = outcome else {
        panic!("expected conflict")
    };
    assert_eq!(paths.len(), 1);
    let conflicts = git_engine::get_branch_integration_conflicts(
        fixture.path(),
        None,
        &worktree_path,
        &request,
        None,
    )
    .expect("temporary merge conflicts");
    assert_eq!(conflicts.len(), paths.len());
    git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        None,
        &worktree_path,
        &request,
        None,
        &[ConflictResolution { path: FILE.to_owned(), choice: ConflictResolutionChoice::Theirs }],
    )
    .expect("resolve temporary merge");
    let result = git_engine::continue_branch_integration_merge(
        fixture.path(),
        &worktree_path,
        &request,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("continue temporary merge");
    assert!(matches!(result, BranchIntegrationOutcome::Applied { .. }));
    assert!(!Path::new(&worktree_path).exists());
    assert_ne!(tip(&fixture.repository, ALTERNATE), alternate);
}

#[test]
fn temporary_merge_abort_prunes_worktree_without_moving_target() {
    let fixture = Fixture::new();
    let alternate = commit(
        &fixture.repository,
        ALTERNATE,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "alternate conflict",
    );
    let request = fixture.request(ALTERNATE, alternate, BranchIntegrationOperation::Merge);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
    let BranchIntegrationOutcome::Conflicted { worktree_path, .. } = outcome else {
        panic!("expected conflict")
    };
    git_engine::abort_branch_integration_merge(fixture.path(), &worktree_path, &request)
        .expect("abort temporary merge");
    assert!(!Path::new(&worktree_path).exists());
    assert_eq!(tip(&fixture.repository, ALTERNATE), alternate);
}

#[test]
fn rebase_conflict_uses_registered_sequencer_for_resolution() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Rebase),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("rebase conflict outcome");
    let BranchIntegrationOutcome::Conflicted {
        worktree_path,
        source_worktree_path: Some(source_path),
        pause: Some(pause),
        paths,
        ..
    } = outcome
    else {
        panic!("expected retained rebase conflict")
    };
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
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Rebase);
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
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    fixture.repository.set_head(FEATURE).expect("source checkout");
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Rebase);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
    let BranchIntegrationOutcome::Conflicted {
        worktree_path,
        source_worktree_path: Some(source_path),
        pause: Some(pause),
        ..
    } = outcome
    else {
        panic!("expected paused rebase")
    };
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
        &[ConflictResolution { path: FILE.to_owned(), choice: ConflictResolutionChoice::Theirs }],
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
        &[ConflictResolution { path: FILE.to_owned(), choice: ConflictResolutionChoice::Theirs }],
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
    assert_eq!(
        git_engine::get_merge_conflicts(&worktree_path).expect("untouched conflicts").len(),
        1
    );
}

#[test]
fn temporary_rebase_abort_prunes_source_worktree() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Rebase);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
    let BranchIntegrationOutcome::Conflicted {
        source_worktree_path: Some(source_path),
        pause: Some(pause),
        ..
    } = outcome
    else {
        panic!("expected paused rebase")
    };
    let sequencer_path = pause.sequencer_path.clone();
    git_engine::abort_branch_integration_rebase(
        fixture.path(),
        &source_path,
        &request,
        pause.clone(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("abort integration rebase");
    assert!(!Path::new(&source_path).exists());
    assert_eq!(tip(&fixture.repository, FEATURE), fixture.feature);
    let unavailable = git_engine::get_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &sequencer_path,
        &request,
        Some(&pause),
    );
    assert!(matches!(
        unavailable,
        Err(Error::RepositoryPathUnavailable { path }) if path.as_path() == Path::new(&sequencer_path)
    ));
}

#[test]
fn interrupted_rebase_continue_cleans_session_refs_before_pruning() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Rebase);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
    let BranchIntegrationOutcome::Conflicted {
        source_worktree_path: Some(source_path),
        pause: Some(pause),
        ..
    } = outcome
    else {
        panic!("expected paused rebase")
    };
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
fn active_source_rebase_conflict_can_continue_without_pruning_checkout() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    fixture.repository.set_head(FEATURE).expect("source checkout");
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Rebase);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
    let BranchIntegrationOutcome::Conflicted {
        worktree_path,
        source_worktree_path: Some(source_path),
        pause: Some(pause),
        ..
    } = outcome
    else {
        panic!("expected paused rebase")
    };
    assert_eq!(source_path, fixture.path());
    git_engine::resolve_branch_integration_conflicts(
        fixture.path(),
        Some(&source_path),
        &worktree_path,
        &request,
        Some(&pause),
        &[ConflictResolution { path: FILE.to_owned(), choice: ConflictResolutionChoice::Theirs }],
    )
    .expect("resolve active source rebase");
    let applied = git_engine::continue_branch_integration_rebase(
        fixture.path(),
        &source_path,
        &request,
        pause,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("continue active source rebase");
    assert!(matches!(applied, BranchIntegrationOutcome::Applied { .. }));
    assert!(fixture.path.exists());
    assert_ne!(tip(&fixture.repository, FEATURE), fixture.feature);
}

#[test]
fn active_source_rebase_conflict_can_abort_without_pruning_checkout() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    fixture.repository.set_head(FEATURE).expect("source checkout");
    checkout(&fixture.repository);
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Rebase);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("conflict");
    let BranchIntegrationOutcome::Conflicted {
        source_worktree_path: Some(source_path),
        pause: Some(pause),
        ..
    } = outcome
    else {
        panic!("expected paused rebase")
    };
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
fn checkout_with_a_missing_gitdir_pointer_still_blocks_integration() {
    let fixture = Fixture::new();
    checkout(&fixture.repository);
    commit(&fixture.repository, ALTERNATE, &[fixture.base], &[(FILE, BASE_CONTENT)], "alternate");
    let alternate_path = fixture.directory.path().join("pointerless-worktree");
    let alternate = fixture.repository.find_reference(ALTERNATE).expect("alternate reference");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&alternate));
    fixture
        .repository
        .worktree("pointerless", &alternate_path, Some(&options))
        .expect("other worktree");
    fs::rename(alternate_path.join(".git"), alternate_path.join(".git.moved"))
        .expect("remove gitdir pointer");
    assert!(alternate_path.is_dir());
    let tip_before = tip(&fixture.repository, ALTERNATE);
    let request = fixture.request(ALTERNATE, tip_before, BranchIntegrationOperation::Merge);
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("pointerless checkout must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::CheckedOutElsewhere { .. } }
    ));
    assert_eq!(tip(&fixture.repository, ALTERNATE), tip_before);
}

#[test]
fn dirty_target_and_other_worktree_checkout_are_typed_refusals() {
    let fixture = Fixture::new();
    fs::write(Path::new(fixture.path()).join(FILE), "dirty\n").expect("dirty file");
    let request = fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward);
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("dirty target must refuse");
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
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("other checkout must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::CheckedOutElsewhere { .. } }
    ));
}

#[test]
fn non_fast_forward_refuses_without_moving_target() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::FastForward);
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("non-fast-forward must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::NonFastForward { .. } }
    ));
    assert_eq!(tip(&fixture.repository, MAIN), main);
}

#[test]
fn merge_commit_replay_is_disabled_in_preview_and_typed_at_execution() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let merged = commit(
        &fixture.repository,
        FEATURE,
        &[fixture.feature, main],
        &[(FILE, FEATURE_CONTENT), (OTHER, "other\n")],
        "source merge",
    );
    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE).expect("preview");
    let candidate = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("target candidate");
    assert_eq!(candidate.rebase_reason, Some(BranchIntegrationBlockReason::MergeCommitReplay));
    let request = BranchIntegrationRequest {
        source_ref: FEATURE.to_owned(),
        target_ref: MAIN.to_owned(),
        expected_source_oid: merged.to_string(),
        expected_target_oid: main.to_string(),
        operation: BranchIntegrationOperation::Rebase,
    };
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("merge commit rebase must refuse");
    assert!(matches!(
        error,
        Error::BranchIntegration { reason: BranchIntegrationRejection::MergeCommitReplay }
    ));
    assert_eq!(tip(&fixture.repository, FEATURE), merged);
}

#[test]
fn rebase_replay_counts_only_source_side_merges_after_large_shared_history() {
    let fixture = Fixture::new();
    let signature = Signature::now("Branch integration fixture", "integration@example.test")
        .expect("signature");
    let base = fixture.repository.find_commit(fixture.base).expect("base commit");
    let tree = base.tree().expect("shared tree");
    let shared = crate::common::commit_chain::write_linear_commits(
        &fixture.repository,
        tree.id(),
        Some(fixture.base),
        SHARED_HISTORY_COMMITS,
        "shared",
    );
    let shared_parent = fixture.repository.find_commit(shared).expect("shared parent");
    let old_feature = fixture.repository.find_commit(fixture.feature).expect("old feature");
    let shared_merge = fixture
        .repository
        .commit(
            None,
            &signature,
            &signature,
            "shared merge",
            &tree,
            &[&shared_parent, &old_feature],
        )
        .expect("shared merge");
    let shared_merge_commit = fixture.repository.find_commit(shared_merge).expect("merge commit");
    let source = fixture
        .repository
        .commit(None, &signature, &signature, "source", &tree, &[&shared_merge_commit])
        .expect("source commit");
    fixture.repository.reference(MAIN, shared_merge, true, "shared target").expect("target ref");
    fixture.repository.reference(FEATURE, source, true, "source tip").expect("source ref");
    checkout(&fixture.repository);
    let (reachable, _) = fixture
        .repository
        .graph_ahead_behind(source, fixture.base)
        .expect("shared history population");
    assert!(reachable > SHARED_HISTORY_COMMITS);

    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE).expect("preview");
    assert!(preview.candidates.len() >= 2, "candidate population");
    let main = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("main candidate");
    assert_eq!(main.source_commit_count, 1);
    assert_eq!(main.rebase_reason, None);

    let source_commit = fixture.repository.find_commit(source).expect("source commit");
    let source_merge = fixture
        .repository
        .commit(
            None,
            &signature,
            &signature,
            "source merge",
            &tree,
            &[&source_commit, &old_feature],
        )
        .expect("source merge");
    fixture
        .repository
        .reference(FEATURE, source_merge, true, "source merge tip")
        .expect("source ref");
    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE)
        .expect("source merge preview");
    assert!(preview.candidates.len() >= 2, "candidate population");
    let main = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("main candidate");
    assert_eq!(main.source_commit_count, 2);
    assert_eq!(main.rebase_reason, Some(BranchIntegrationBlockReason::MergeCommitReplay));
}

#[test]
fn locked_target_refuses_and_restores_the_checkout() {
    let fixture = Fixture::new();
    let lock = fixture.repository.path().join("refs/heads/main.lock");
    fs::write(&lock, "held").expect("lock target branch");
    let request = fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward);
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("locked target must refuse");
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

#[test]
fn rebase_ignores_dirty_target_worktree() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    fs::write(fixture.path.join(OTHER), "dirty\n").expect("dirty target");
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Rebase);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("rebase");
    assert!(matches!(outcome, BranchIntegrationOutcome::Applied { .. }));
    assert_eq!(tip(&fixture.repository, MAIN), main);
    assert_eq!(fs::read_to_string(fixture.path.join(OTHER)).expect("target file"), "dirty\n");
}

#[test]
fn rebase_ignores_target_checked_out_in_another_worktree() {
    let fixture = Fixture::new();
    let alternate = commit(
        &fixture.repository,
        ALTERNATE,
        &[fixture.base],
        &[(FILE, BASE_CONTENT), (OTHER, "other\n")],
        "alternate",
    );
    let alternate_path = fixture.directory.path().join("target-worktree");
    let branch = fixture.repository.find_reference(ALTERNATE).expect("alternate branch");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&branch));
    fixture
        .repository
        .worktree("target-worktree", &alternate_path, Some(&options))
        .expect("target worktree");
    let request = fixture.request(ALTERNATE, alternate, BranchIntegrationOperation::Rebase);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("rebase");
    assert!(matches!(outcome, BranchIntegrationOutcome::Applied { .. }));
    assert_eq!(tip(&fixture.repository, ALTERNATE), alternate);
}

#[test]
fn undo_requires_latest_integration_reflog_entry() {
    let fixture = Fixture::new();
    let request = fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward);
    git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("fast forward");
    let undone = git_engine::undo_branch_integration(
        fixture.path(),
        MAIN,
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
    )
    .expect("undo integration");
    assert!(matches!(undone, BranchIntegrationOutcome::Undone { .. }));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.base);
    assert_eq!(fs::read_to_string(fixture.path.join(FILE)).expect("restored file"), BASE_CONTENT);
    let stale = git_engine::undo_branch_integration(
        fixture.path(),
        MAIN,
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
    );
    assert!(matches!(
        stale,
        Err(Error::BranchIntegration { reason: BranchIntegrationRejection::Stale { .. } })
    ));
}

#[test]
fn undo_recognises_integration_recorded_with_the_legacy_reflog_message() {
    let fixture = Fixture::new();
    fixture
        .repository
        .reference_matching(MAIN, fixture.feature, true, fixture.base, LEGACY_INTEGRATION_REFLOG)
        .expect("legacy integration entry");
    checkout(&fixture.repository);
    assert_eq!(
        reflog_messages(&fixture.repository, MAIN)[0],
        LEGACY_INTEGRATION_REFLOG,
        "legacy entry is the latest reflog entry"
    );
    let undone = git_engine::undo_branch_integration(
        fixture.path(),
        MAIN,
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
    )
    .expect("undo legacy integration");
    assert!(matches!(undone, BranchIntegrationOutcome::Undone { .. }));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.base);
    assert_eq!(fs::read_to_string(fixture.path.join(FILE)).expect("restored file"), BASE_CONTENT);
}

#[test]
fn undo_preview_refuses_dirty_checked_out_branch() {
    let fixture = Fixture::new();
    git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("fast forward");
    fs::write(fixture.path.join(FILE), "dirty\n").expect("dirty target");
    let preview = git_engine::preview_undo_branch_integration(
        fixture.path(),
        MAIN,
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
    );
    assert!(matches!(
        preview,
        Err(Error::BranchIntegration { reason: BranchIntegrationRejection::DirtyTarget { .. } })
    ));
    let undo = git_engine::undo_branch_integration(
        fixture.path(),
        MAIN,
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
    );
    assert!(matches!(
        undo,
        Err(Error::BranchIntegration { reason: BranchIntegrationRejection::DirtyTarget { .. } })
    ));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.feature);
}

#[test]
fn undo_preview_refuses_branch_checked_out_in_another_worktree() {
    let fixture = Fixture::new();
    git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("fast forward");
    fixture.repository.set_head(FEATURE).expect("switch root branch");
    checkout(&fixture.repository);
    let alternate_path = fixture.directory.path().join("undo-worktree");
    let main = fixture.repository.find_reference(MAIN).expect("main reference");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&main));
    fixture.repository.worktree("undo", &alternate_path, Some(&options)).expect("main worktree");
    let preview = git_engine::preview_undo_branch_integration(
        fixture.path(),
        MAIN,
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
    );
    assert!(matches!(
        preview,
        Err(Error::BranchIntegration {
            reason: BranchIntegrationRejection::CheckedOutElsewhere { path, .. }
        }) if path == alternate_path.canonicalize().expect("worktree path").to_str().expect("utf8 path")
    ));
    let undo = git_engine::undo_branch_integration(
        fixture.path(),
        MAIN,
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
    );
    assert!(matches!(
        undo,
        Err(Error::BranchIntegration {
            reason: BranchIntegrationRejection::CheckedOutElsewhere { .. }
        })
    ));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.feature);
}

#[test]
fn undo_refuses_matching_oids_from_unrelated_reflog_entry() {
    let fixture = Fixture::new();
    fixture
        .repository
        .reference_matching(MAIN, fixture.feature, true, fixture.base, "unrelated branch move")
        .expect("unrelated move");
    let error = git_engine::undo_branch_integration(
        fixture.path(),
        MAIN,
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
    )
    .expect_err("unrelated reflog must refuse");
    assert!(matches!(error, Error::Validation { .. }));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.feature);
}

#[test]
fn undo_refuses_pull_rebase_reflog_without_integration_message() {
    let fixture = Fixture::new();
    fixture
        .repository
        .reference_matching(FEATURE, fixture.base, true, fixture.feature, PULL_REBASE_REFLOG)
        .expect("unrelated pull rebase entry");
    let error = git_engine::undo_branch_integration(
        fixture.path(),
        FEATURE,
        &fixture.base.to_string(),
        &fixture.feature.to_string(),
    )
    .expect_err("pull rebase must not be undone as drag integration");
    assert!(matches!(error, Error::Git { .. } | Error::Validation { .. }));
    assert_eq!(tip(&fixture.repository, FEATURE), fixture.base);
}

#[test]
fn moved_commit_pages_cover_all_commits_without_empty_population() {
    let fixture = Fixture::new();
    let first = git_engine::list_branch_integration_moved_commits(
        fixture.path(),
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
        0,
        1,
    )
    .expect("first page");
    let second = git_engine::list_branch_integration_moved_commits(
        fixture.path(),
        &fixture.feature.to_string(),
        &fixture.base.to_string(),
        1,
        1,
    )
    .expect("second page");
    assert_eq!(first.len(), 1);
    assert_eq!(first[0], fixture.feature.to_string());
    assert_eq!(second.len(), 0);
}

#[test]
fn moved_commit_pages_extend_beyond_preview_limit() {
    let fixture = Fixture::new();
    let mut source = fixture.feature;
    let mut additional = 0usize;
    for index in 0..34 {
        let content = format!("feature-{index}\n");
        source =
            commit(&fixture.repository, FEATURE, &[source], &[(FILE, &content)], "feature step");
        additional += 1;
    }
    let expected = 1 + additional;
    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE).expect("preview");
    assert!(preview.candidates.len() >= 2);
    let candidate = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("main candidate");
    assert_eq!(candidate.source_commit_count as usize, expected);
    assert_eq!(candidate.moved_commit_ids.len(), 32);
    let first = git_engine::list_branch_integration_moved_commits(
        fixture.path(),
        &source.to_string(),
        &fixture.base.to_string(),
        0,
        32,
    )
    .expect("first page");
    let second = git_engine::list_branch_integration_moved_commits(
        fixture.path(),
        &source.to_string(),
        &fixture.base.to_string(),
        32,
        32,
    )
    .expect("second page");
    assert_eq!(first.len() + second.len(), expected);
    assert_eq!(second.len(), expected - first.len());
    assert_eq!(first[0], source.to_string());
}

#[cfg(unix)]
#[test]
fn symlinked_repository_path_matches_current_worktree() {
    let fixture = Fixture::new();
    let alias = fixture.directory.path().join("repo-alias");
    std::os::unix::fs::symlink(&fixture.path, &alias).expect("repository alias");
    let alias = alias.to_str().expect("alias path");
    let preview = git_engine::preview_branch_integration(alias, FEATURE).expect("preview");
    assert!(preview.candidates.len() >= 2);
    let main = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("main candidate");
    assert_eq!(main.blocked_reason, None);
    git_engine::integrate_branches(
        alias,
        &fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("integration through alias");
    assert_eq!(tip(&fixture.repository, MAIN), fixture.feature);
}

const SCRATCH: &str = "scratch.txt";
const ADDED: &str = "added.txt";
const ADDITION: &str = "refs/heads/addition";
const NESTED_DIRECTORY: &str = "docs";
const NESTED_FILE: &str = "docs/guide.txt";
const NESTED_BASENAME: &str = "guide.txt";
const DIRTY_SOURCE_PATH_COUNT: usize = 40;
const REPORTED_DIRTY_PATH_LIMIT: usize = 32;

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
fn unrelated_dirty_files_do_not_block_fast_forward_or_merge_preview() {
    let fixture = Fixture::new();
    fs::write(fixture.path.join(SCRATCH), "unrelated\n").expect("untracked file");
    assert_eq!(main_candidate_reason(&fixture), None);
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("fast forward past unrelated untracked file");
    assert!(matches!(outcome, BranchIntegrationOutcome::Applied { .. }));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.feature);
    assert_eq!(fs::read_to_string(fixture.path.join(SCRATCH)).expect("scratch"), "unrelated\n");
}

#[test]
fn unrelated_modified_file_does_not_block_a_clean_merge() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    fs::write(fixture.path.join(OTHER), "locally edited\n").expect("modified tracked file");
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Merge),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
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
    let error = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("overlapping dirty file must refuse");
    let (paths, omitted) = dirty_target_paths(error);
    assert_eq!(paths, vec![FILE.to_owned()]);
    assert_eq!(omitted, 0);
    assert!(paths.iter().all(|path| !Path::new(path).is_absolute()));
    assert_eq!(tip(&fixture.repository, MAIN), fixture.base);
}

#[test]
fn dirty_source_preview_reports_the_bounded_path_set_and_omitted_count() {
    let fixture = Fixture::new();
    fixture.repository.set_head(FEATURE).expect("source checkout");
    checkout(&fixture.repository);
    let all_paths: Vec<String> =
        (0..DIRTY_SOURCE_PATH_COUNT).map(|index| format!("dirty-{index:02}.txt")).collect();
    assert!(all_paths.len() > REPORTED_DIRTY_PATH_LIMIT, "dirty path population above cap");
    for path in &all_paths {
        fs::write(fixture.path.join(path), "untracked\n").expect("dirty source path");
    }

    let preview = git_engine::preview_branch_integration(fixture.path(), FEATURE)
        .expect("preview dirty source");
    assert!(preview.candidates.len() >= 2, "candidate population");
    let main = preview
        .candidates
        .iter()
        .find(|candidate| candidate.target_ref == MAIN)
        .expect("main candidate");
    let Some(BranchIntegrationBlockReason::DirtySource { paths, omitted }) = &main.rebase_reason
    else {
        panic!("expected dirty source reason, got {:?}", main.rebase_reason);
    };
    assert!(paths.len() > 1, "reported dirty path population");
    let expected: Vec<String> = all_paths.iter().take(REPORTED_DIRTY_PATH_LIMIT).cloned().collect();
    assert_eq!(paths, &expected);
    assert_eq!(*omitted, DIRTY_SOURCE_PATH_COUNT - REPORTED_DIRTY_PATH_LIMIT);
}

#[test]
fn staged_conflict_paths_report_the_bounded_path_set_and_omitted_count() {
    let fixture = Fixture::new();
    let target = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    let all_paths: Vec<String> =
        (0..DIRTY_SOURCE_PATH_COUNT).map(|index| format!("staged-{index:02}.txt")).collect();
    assert!(all_paths.len() > REPORTED_DIRTY_PATH_LIMIT, "staged path population above cap");
    for path in &all_paths {
        fs::write(fixture.path.join(path), "staged\n").expect("staged path");
    }
    let mut index = fixture.repository.index().expect("index");
    for path in &all_paths {
        index.add_path(Path::new(path)).expect("stage path");
    }
    index.write().expect("write index");

    let error = git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, target, BranchIntegrationOperation::Merge),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("staged files must refuse a conflicting merge");
    let (paths, omitted) = dirty_target_paths(error);
    assert!(paths.len() > 1, "reported staged path population");
    let expected: Vec<String> = all_paths.iter().take(REPORTED_DIRTY_PATH_LIMIT).cloned().collect();
    assert_eq!(paths, expected);
    assert_eq!(omitted, DIRTY_SOURCE_PATH_COUNT - REPORTED_DIRTY_PATH_LIMIT);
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
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("untracked overlap must refuse");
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
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("nested overlap must refuse");
    assert_eq!(dirty_target_paths(error), (vec![NESTED_FILE.to_owned()], 0));
}

#[test]
fn staged_unrelated_file_blocks_a_conflicting_merge_but_unstaged_does_not() {
    let fixture = Fixture::new();
    let main = commit(
        &fixture.repository,
        MAIN,
        &[fixture.base],
        &[(FILE, MAIN_CONTENT)],
        "main conflict",
    );
    checkout(&fixture.repository);
    fs::write(fixture.path.join(SCRATCH), "staged\n").expect("scratch file");
    let mut index = fixture.repository.index().expect("index");
    index.add_path(Path::new(SCRATCH)).expect("stage scratch");
    index.write().expect("write index");
    let request = fixture.request(MAIN, main, BranchIntegrationOperation::Merge);
    let error = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect_err("staged unrelated file must refuse a conflicting merge");
    assert_eq!(dirty_target_paths(error), (vec![SCRATCH.to_owned()], 0));
    assert!(!fixture.repository.path().join("MERGE_HEAD").exists());
    index.remove_path(Path::new(SCRATCH)).expect("unstage scratch");
    index.write().expect("write index");
    let outcome = git_engine::integrate_branches(
        fixture.path(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("unstaged unrelated file allows the conflict surface");
    assert!(matches!(outcome, BranchIntegrationOutcome::Conflicted { .. }));
    assert_eq!(fs::read_to_string(fixture.path.join(SCRATCH)).expect("kept"), "staged\n");
}

fn reflog_messages(repository: &Repository, reference: &str) -> Vec<String> {
    let reflog = repository.reflog(reference).expect("reflog");
    reflog
        .iter()
        .map(|entry| entry.message().expect("message").expect("utf8 message").to_owned())
        .collect()
}

#[test]
fn fast_forward_integration_writes_ticket_free_reflog_message() {
    let fixture = Fixture::new();
    let entries_before = reflog_messages(&fixture.repository, MAIN).len();
    git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, fixture.base, BranchIntegrationOperation::FastForward),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("fast-forward");
    let messages = reflog_messages(&fixture.repository, MAIN);
    assert!(messages.len() > entries_before);
    assert_eq!(messages[0], INTEGRATION_REFLOG);
    assert!(messages.iter().all(|message| !message.contains(TICKET_ID_MARKER)), "{messages:?}");
}

#[test]
fn rebase_integration_writes_ticket_free_reflog_message() {
    let fixture = Fixture::new();
    let main = fixture.advance_main("other\n");
    let entries_before = reflog_messages(&fixture.repository, FEATURE).len();
    git_engine::integrate_branches(
        fixture.path(),
        &fixture.request(MAIN, main, BranchIntegrationOperation::Rebase),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("rebase");
    let messages = reflog_messages(&fixture.repository, FEATURE);
    assert!(messages.len() > entries_before);
    assert_eq!(messages[0], INTEGRATION_REFLOG);
    assert!(messages.iter().all(|message| !message.contains(TICKET_ID_MARKER)), "{messages:?}");
}
