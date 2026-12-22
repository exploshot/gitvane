use shared_errors::Error;
use shared_types::JobId;
use shared_types::JobPhase;
use shared_types::RebaseAction;
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::jobs::GitOperationKind;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::GrantSource;
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::repository_scope::RestoredGrant;
use workspace_runtime::repository_scope::repository_identity_from_directory;

const DEADLINE: Duration = Duration::from_secs(10);
const REPLAY_STEP_COUNT: usize = 2;
const RESTART_SOURCE_ENV: &str = "NGG_1495_RESTART_SOURCE";
const RESTART_SEQUENCER_ENV: &str = "NGG_1495_RESTART_SEQUENCER";
const RESTART_REFUSE_ENV: &str = "NGG_1495_RESTART_REFUSE";
const RESTART_WORKER_TEST: &str = "repository_scope::retained_sequencer_restart_worker";
const RESTART_WORKER_MARKER: &str = "ngg-1495-restart-worker-ran";
#[cfg(target_os = "linux")]
const DIFFERENT_DEVICE_MASK: u64 = 1;

fn enroll(scope: &RepositoryScope, path: &Path) -> String {
    let identity = repository_identity_from_directory(path).unwrap();
    let recorded = identity.as_str().to_owned();
    scope.grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    recorded
}

#[test]
fn admission_refuses_an_existing_non_repository_and_an_ungranted_repository() {
    let root = tempfile::tempdir().expect("temporary root");
    let plain = root.path().join("plain");
    std::fs::create_dir(&plain).expect("plain directory");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let scope = RepositoryScope::default();

    assert!(matches!(
        scope.admit(&plain),
        Err(Error::RepositoryNotInSession { path: Some(path) }) if path == plain
    ));
    assert!(matches!(
        scope.admit(&repository),
        Err(Error::RepositoryNotInSession { path: Some(path) }) if path == repository
    ));
}

#[cfg(unix)]
#[test]
fn re_admission_refuses_replaced_git_directory_with_same_worktree_identity() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&checkout).expect("checkout");
    git2::Repository::init(&replacement).expect("replacement");
    let scope = RepositoryScope::default();
    let identity = enroll(&scope, &checkout);
    let admitted = scope.admit(&checkout).expect("original admission");
    std::fs::rename(checkout.join(".git"), root.path().join("parked.git"))
        .expect("park original Git metadata");
    std::fs::rename(replacement.join(".git"), checkout.join(".git")).expect("replace Git metadata");
    assert_eq!(
        repository_identity_from_directory(&checkout).expect("same worktree directory").as_str(),
        identity.as_str()
    );
    assert!(matches!(scope.admit(&checkout), Err(Error::RepositoryNotInSession { .. })));
    assert!(matches!(
        scope.validate_repository_admission(&admitted),
        Err(Error::RepositoryPathUnavailable { .. })
    ));
}

fn rebase_commit(repository: &git2::Repository, contents: &str) -> git2::Oid {
    let workdir = repository.workdir().unwrap();
    std::fs::write(workdir.join("file.txt"), contents).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
    let signature = git2::Signature::now("Scope test", "scope@example.test").unwrap();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            contents,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

fn conflicted_rebase(path: &Path) -> std::path::PathBuf {
    let repository = git2::Repository::init(path).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("user.name", "Scope test").unwrap();
    config.set_str("user.email", "scope@example.test").unwrap();
    let base = rebase_commit(&repository, "base\n");
    rebase_commit(&repository, "one\n");
    let head = rebase_commit(&repository, "two\n");
    let mut plan =
        git_engine::build_rebase_plan(path.to_str().unwrap(), &base.to_string(), &head.to_string())
            .unwrap();
    assert_eq!(plan.steps.len(), REPLAY_STEP_COUNT);
    plan.steps[0].action = RebaseAction::Drop;
    match git_engine::execute_rebase_plan(
        path.to_str().unwrap(),
        plan,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err()
    {
        Error::RebaseConflict { sequencer_path, .. } => sequencer_path,
        error => panic!("expected rebase conflict, got {error:?}"),
    }
}

#[cfg(unix)]
fn copy_directory_contents(source: &Path, destination: &Path) {
    std::fs::create_dir(destination).unwrap();
    for item in std::fs::read_dir(source).unwrap() {
        let item = item.unwrap();
        let from = item.path();
        let to = destination.join(item.file_name());
        let kind = item.file_type().unwrap();
        if kind.is_dir() {
            copy_directory_contents(&from, &to);
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&from).unwrap(), &to).unwrap();
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn stable_repository_alias_validates_under_canonical_binding_and_retarget_refuses() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    git2::Repository::init(&first).unwrap();
    git2::Repository::init(&second).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &first);
    enroll(&scope, &second);
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&first, &alias).unwrap();

    let admission = scope.admit(&alias).unwrap();
    admission.with_binding(|| scope.validate_repository_admission(&admission)).unwrap();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&second, &alias).unwrap();
    assert!(matches!(
        admission.with_binding(|| scope.validate_repository_admission(&admission)),
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[cfg(unix)]
#[test]
fn retained_sequencer_restart_worker() {
    let Ok(source) = std::env::var(RESTART_SOURCE_ENV) else { return };
    let sequencer = std::path::PathBuf::from(std::env::var(RESTART_SEQUENCER_ENV).unwrap());
    let scope = RepositoryScope::default();
    enroll(&scope, Path::new(&source));
    if std::env::var_os(RESTART_REFUSE_ENV).is_some() {
        assert!(matches!(
            scope.admit(&sequencer),
            Err(Error::RepositoryPathUnavailable { path }) if path == sequencer
        ));
        println!("{RESTART_WORKER_MARKER}");
        return;
    }
    let admission = scope.admit(&sequencer).unwrap();
    assert_eq!(admission.canonical(), sequencer.as_path());
    scope.validate_repository_admission(&admission).unwrap();
    println!("{RESTART_WORKER_MARKER}");
}

#[cfg(unix)]
#[test]
fn retained_sequencer_is_admitted_with_a_fresh_process_registry() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", RESTART_WORKER_TEST, "--nocapture"])
        .env(RESTART_SOURCE_ENV, &source)
        .env(RESTART_SEQUENCER_ENV, &sequencer)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(RESTART_WORKER_MARKER));
}

#[cfg(unix)]
#[test]
fn byte_identical_sequencer_copy_is_refused_with_a_fresh_process_registry() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let parked = root.path().join("original-sequencer");
    std::fs::rename(&sequencer, &parked).unwrap();
    copy_directory_contents(&parked, &sequencer);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", RESTART_WORKER_TEST, "--nocapture"])
        .env(RESTART_SOURCE_ENV, &source)
        .env(RESTART_SEQUENCER_ENV, &sequencer)
        .env(RESTART_REFUSE_ENV, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(RESTART_WORKER_MARKER));
}

#[test]
fn unreadable_unrelated_grant_keeps_unknown_repository_refusal_opaque() {
    let root = tempfile::tempdir().unwrap();
    let stale = root.path().join("stale");
    git2::Repository::init(&stale).unwrap();
    let unknown = root.path().join("unknown");
    git2::Repository::init(&unknown).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &stale);
    std::fs::rename(stale.join(".git"), stale.join(".git-unavailable")).unwrap();

    assert!(matches!(
        scope.admit(&unknown),
        Err(Error::RepositoryNotInSession { path: Some(path) }) if path == unknown
    ));
}

#[test]
fn forged_and_foreign_rebase_sequencers_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let sequencer = conflicted_rebase(&source);
    let foreign = root.path().join("foreign");
    let foreign_sequencer = conflicted_rebase(&foreign);
    let forged = root.path().join("forged");
    git2::Repository::init(&forged).unwrap();
    let scope = RepositoryScope::default();
    enroll(&scope, &source);

    let traversed = sequencer.join("..").join(sequencer.file_name().unwrap());
    for refused in [&foreign_sequencer, &forged, &traversed] {
        assert!(matches!(scope.admit(refused), Err(Error::RepositoryNotInSession { .. })));
    }
    #[cfg(unix)]
    {
        let alias = root.path().join("sequencer-alias");
        std::os::unix::fs::symlink(&sequencer, &alias).unwrap();
        assert!(matches!(scope.admit(&alias), Err(Error::RepositoryNotInSession { .. })));
    }
}

#[cfg(unix)]
#[test]
fn clone_spawn_guard_refuses_a_parent_replaced_after_open() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).unwrap();
    let parent_fd: OwnedFd = std::fs::File::open(&parent).unwrap().into();
    std::fs::rename(&parent, root.path().join("moved")).unwrap();
    std::fs::create_dir(&parent).unwrap();
    let scope = RepositoryScope::default();
    assert!(matches!(
        scope.guard_clone_destination(&parent.join("clone"), &parent_fd),
        Err(Error::RemoteClone { .. })
    ));
}

#[test]
fn admissions_are_bound_to_the_issuing_scope_not_just_inode_and_generation() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let first = RepositoryScope::default();
    let other = RepositoryScope::default();
    assert!(matches!(first.admit(root.path()), Err(Error::RepositoryNotInSession { .. })));
    assert_eq!(enroll(&first, root.path()), enroll(&other, root.path()));
    let admission = first.admit(root.path()).unwrap();
    first.validate_repository_admission(&admission).unwrap();
    assert!(matches!(
        other.validate_repository_admission(&admission),
        Err(Error::RepositoryNotInSession { .. })
    ));
    other.validate_repository_admission(&other.admit(root.path()).unwrap()).unwrap();
}

#[test]
fn restoration_reports_a_repository_that_can_no_longer_be_opened_as_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let broken = root.path().join("broken");
    git2::Repository::init(&broken).unwrap();
    let recorded = repository_identity_from_directory(&broken).unwrap();
    std::fs::remove_file(broken.join(".git").join("HEAD")).unwrap();
    assert!(git2::Repository::open(&broken).is_err());
    let scope = RepositoryScope::default();
    assert_eq!(
        scope.restore_authorized_repository_grant(recorded.as_str(), &broken, || Ok(())).unwrap(),
        RestoredGrant::Unavailable(shared_types::RepositoryUnavailableReason::InvalidRepository)
    );
    assert_eq!(scope.list().unwrap().len(), 0);
}

#[test]
fn restoration_requires_exact_identity_and_is_scoped_to_the_receiving_instance() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("original");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&original).unwrap();
    git2::Repository::init(&replacement).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let original_metadata = original.metadata().unwrap();
        let replacement_metadata = replacement.metadata().unwrap();
        assert_eq!(original_metadata.dev(), replacement_metadata.dev());
        assert_ne!(original_metadata.ino(), replacement_metadata.ino());
    }
    let recorded = repository_identity_from_directory(&original).unwrap();
    let scope = RepositoryScope::default();
    assert_eq!(
        scope
            .restore_authorized_repository_grant(recorded.as_str(), &replacement, || Ok(()))
            .unwrap(),
        RestoredGrant::IdentityMismatch
    );
    assert_eq!(
        scope
            .restore_authorized_repository_grant(
                recorded.as_str(),
                &root.path().join("missing"),
                || Ok(())
            )
            .unwrap(),
        RestoredGrant::Unavailable(shared_types::RepositoryUnavailableReason::Missing)
    );
    assert_eq!(scope.list().unwrap().len(), 0);
    assert_eq!(
        scope.restore_authorized_repository_grant(recorded.as_str(), &original, || Ok(())).unwrap(),
        RestoredGrant::Granted
    );
    assert_eq!(scope.list().unwrap().len(), 1);
    scope.validate_repository_admission(&scope.admit(&original).unwrap()).unwrap();
    assert!(matches!(
        RepositoryScope::default().admit(&original),
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_rejects_a_device_change_even_when_the_inode_matches() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).unwrap();
    let canonical = repository.canonicalize().unwrap();
    let metadata = canonical.metadata().unwrap();
    let recorded =
        format!("directory:{}:{}", metadata.dev() ^ DIFFERENT_DEVICE_MASK, metadata.ino());
    let scope = RepositoryScope::default();
    assert_eq!(
        scope.restore_authorized_repository_grant(&recorded, &canonical, || Ok(())).unwrap(),
        RestoredGrant::IdentityMismatch
    );
    assert!(scope.granted_repository_identities().unwrap().is_empty());
}

#[derive(Clone, Copy)]
enum Change {
    Revoke,
    Replace,
    Regrant,
}

async fn queued_change(change: Change) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    git2::Repository::init(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = enroll(&scope, &path);
    let admission = scope.admit(&path).unwrap();
    let common = admission.common().to_path_buf();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held_common = common.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(held_common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let job = JobId { query_key: "queued-scope".to_owned(), sequence: 1 };
    let queued_job = job.clone();
    let queued_scheduler = scheduler.clone();
    let queued_scope = Arc::clone(&scope);
    let marker = path.join("unauthorized-effect");
    let queued_marker = marker.clone();
    let queued = tokio::spawn(async move {
        queued_scheduler
            .run(GitOperationKind::Mutation, Some(common.clone()), Some(queued_job), move |_| {
                queued_scope.validate_repository_admission(&admission)?;
                std::fs::write(queued_marker, "effect").unwrap();
                Ok(())
            })
            .await
    });
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(&job) {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    match change {
        Change::Revoke => {
            assert!(scope.remove_repository_grant(&identity).unwrap());
        }
        Change::Regrant => {
            assert!(scope.remove_repository_grant(&identity).unwrap());
            assert_eq!(enroll(&scope, &path), identity);
        }
        Change::Replace => {
            let old = root.path().join("old");
            std::fs::rename(&path, &old).unwrap();
            std::fs::create_dir(&path).unwrap();
            std::fs::rename(old.join(".git"), path.join(".git")).unwrap();
            assert_ne!(enroll(&scope, &path), identity);
        }
    }
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, held).await.unwrap().unwrap().unwrap();
    let error = tokio::time::timeout(DEADLINE, queued).await.unwrap().unwrap().unwrap_err();
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    assert!(!marker.exists(), "stale admission must never execute its operation");
    assert!(matches!(scheduler.poll(&job).unwrap().phase, JobPhase::Failed { .. }));
    if !matches!(change, Change::Revoke) {
        scope.validate_repository_admission(&scope.admit(&path).unwrap()).unwrap();
    }
}

#[tokio::test]
async fn queued_revocation_refuses_execution() {
    queued_change(Change::Revoke).await;
}
#[tokio::test]
async fn queued_inode_replacement_refuses_execution() {
    queued_change(Change::Replace).await;
}
#[tokio::test]
async fn queued_same_inode_regrant_refuses_execution() {
    queued_change(Change::Regrant).await;
}

#[cfg(unix)]
#[test]
fn a_live_pin_prevents_deleted_directory_inode_reuse_and_fresh_grants_still_work() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    git2::Repository::init(&path).unwrap();
    let original = repository_identity_from_directory(&path).unwrap();
    let scope = RepositoryScope::default();
    scope.grant_repository_identity(original.clone(), &path, GrantSource::UserDialog).unwrap();
    std::fs::remove_dir_all(&path).unwrap();
    assert!(matches!(
        scope.admit(&path),
        Err(shared_errors::Error::RepositoryPathUnavailable { .. })
    ));
    git2::Repository::init(&path).unwrap();
    let replacement = repository_identity_from_directory(&path).unwrap();
    assert_ne!(original, replacement, "the live directory descriptor prevents inode reuse");
    assert!(!scope.list().unwrap().iter().any(|(identity, _)| identity == &replacement));
    assert_eq!(scope.list().unwrap().len(), 1);
    assert!(scope.remove(&original).unwrap().is_some());
    scope.grant_repository_identity(replacement.clone(), &path, GrantSource::UserDialog).unwrap();
    assert!(scope.admit(&path).is_ok());
}

#[cfg(unix)]
#[test]
fn stale_identity_cannot_be_pinned_using_a_different_canonical_directory_or_file() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    git2::Repository::init(&first).unwrap();
    git2::Repository::init(&second).unwrap();
    let scope = RepositoryScope::default();
    let first_identity = repository_identity_from_directory(&first).unwrap();
    assert!(matches!(
        scope.grant_repository_identity(first_identity.clone(), &second, GrantSource::UserDialog),
        Err(shared_errors::Error::RepositoryNotInSession { .. })
    ));
    let file = root.path().join("file");
    std::fs::write(&file, "not a directory").unwrap();
    assert!(
        scope.grant_repository_identity(first_identity, &file, GrantSource::UserDialog).is_err()
    );
    assert_eq!(scope.list().unwrap().len(), 0);
}
