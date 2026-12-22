#![cfg(unix)]

use agents::{
    LeaseError, LeaseId, PublicationPermit, RepositoryLeaseAcquire, RepositoryLeaseBackend,
    RepositoryLeaseHolder, RepositoryLeasePermit,
};
#[cfg(feature = "lease-test-support")]
use std::io::BufRead;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use workspace_runtime::repository_leases::RepositoryLocalLeaseBackend;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
#[cfg(feature = "lease-test-support")]
use crate::stored_devices::{CONTROL_HEADER_SIZE, LOCK_SLOT_SIZE, rewrite_stored_devices};

#[cfg(feature = "lease-test-support")]
type LeaseTestResult<T> = Result<T, Box<dyn std::error::Error>>;

#[cfg(feature = "lease-test-support")]
fn change_lease_device_records(path: &std::path::Path) -> LeaseTestResult<()> {
    let repository =
        path.to_str().ok_or_else(|| std::io::Error::other("repository path is not UTF-8"))?;
    let common = git_engine::repository_identity(repository)?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(common.join("gitvane-lease.lock"))?;
    for offset in [0, LOCK_SLOT_SIZE] {
        rewrite_stored_devices(&lock, offset, LOCK_SLOT_SIZE, 2)?;
    }
    let control = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(common.join("gitvane-lease-control"))?;
    rewrite_stored_devices(&control, 0, CONTROL_HEADER_SIZE, 1)?;
    lock.sync_all()?;
    control.sync_all()?;
    Ok(())
}
const FOREIGN_CONTROL_BYTES: &[u8] = b"foreign replacement";
const CHILD_PATH: &str = "NGG474_REPOSITORY_LEASE_CHILD_PATH";
#[cfg(feature = "lease-test-support")]
const CHILD_PHASE: &str = "NGG474_REPOSITORY_LEASE_PHASE";
#[cfg(feature = "lease-test-support")]
const CHILD_ACTION: &str = "NGG474_REPOSITORY_LEASE_ACTION";
#[cfg(feature = "lease-test-support")]
const CHILD_ACQUIRE: &str = "acquire";
#[cfg(feature = "lease-test-support")]
const CHILD_RELEASE: &str = "release";
#[cfg(feature = "lease-test-support")]
const CHILD_BREAK: &str = "break";

struct ChildGuard {
    child: Child,
    stdout: Option<std::io::BufReader<std::process::ChildStdout>>,
    finished: bool,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn setup() -> (tempfile::TempDir, Arc<RepositoryScope>, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("fixture"), "fixture\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(std::path::Path::new("fixture")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let path = root.path().canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    (root, scope, path)
}

fn linked_worktree(path: &std::path::Path, name: &str) -> PathBuf {
    let linked = path.join(name);
    git_engine::add_worktree(
        path.to_str().unwrap(),
        name,
        name,
        name,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    linked.canonicalize().unwrap()
}

fn child(test_name: &str, path: &std::path::Path) -> ChildGuard {
    let child = Command::new(std::env::current_exe().unwrap())
        .arg(test_name)
        .arg("--exact")
        .arg("--nocapture")
        .env(CHILD_PATH, path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    ChildGuard { child, stdout: None, finished: false }
}

#[cfg(feature = "lease-test-support")]
fn phase_name(
    phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
) -> &'static str {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::*;
    match phase {
        BeforeLockCreate => "before-lock-create",
        LockCreated => "lock-created",
        NoControlSlotWrittenBeforeFileSync => "no-control-slot",
        NoControlFileSyncedBeforeDirectorySync => "no-control-file-sync",
        NoControlWritten => "no-control-written",
        ControlCreated => "control-created",
        ControlBoundSlotWrittenBeforeFileSync => "control-bound-slot",
        ControlBoundFileSyncedBeforeDirectorySync => "control-bound-file-sync",
        ControlBoundWritten => "control-bound-written",
        ControlHeaderFrameWrittenBeforeFileSync => "control-frame",
        ControlWritten => "control-written",
        EstablishedSlotWrittenBeforeFileSync => "established-slot",
        EstablishedFileSyncedBeforeDirectorySync => "established-file-sync",
        EstablishedWritten => "established-written",
        BeforeInactiveFrameWrite => "before-inactive-frame",
        InactiveFrameWrittenBeforeFileSync => "inactive-frame",
        InactiveFrameWritten => "inactive-written",
        BeforeReleaseFrameWrite => "before-release-frame-write",
        BeforeReleaseUnlock => "before-release-unlock",
        BeforeBreakUnlock => "before-break-unlock",
        RepositoryLockAcquired => "repository-lock-acquired",
        AfterRunLeaseCheck => "after-run-lease-check",
    }
}

#[cfg(feature = "lease-test-support")]
fn phase_from_name(value: &str) -> workspace_runtime::repository_leases::RepositoryLeaseTestPhase {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::*;
    match value {
        "before-lock-create" => BeforeLockCreate,
        "lock-created" => LockCreated,
        "no-control-slot" => NoControlSlotWrittenBeforeFileSync,
        "no-control-file-sync" => NoControlFileSyncedBeforeDirectorySync,
        "no-control-written" => NoControlWritten,
        "control-created" => ControlCreated,
        "control-bound-slot" => ControlBoundSlotWrittenBeforeFileSync,
        "control-bound-file-sync" => ControlBoundFileSyncedBeforeDirectorySync,
        "control-bound-written" => ControlBoundWritten,
        "control-frame" => ControlHeaderFrameWrittenBeforeFileSync,
        "control-written" => ControlWritten,
        "established-slot" => EstablishedSlotWrittenBeforeFileSync,
        "established-file-sync" => EstablishedFileSyncedBeforeDirectorySync,
        "established-written" => EstablishedWritten,
        "before-inactive-frame" => BeforeInactiveFrameWrite,
        "inactive-frame" => InactiveFrameWrittenBeforeFileSync,
        "inactive-written" => InactiveFrameWritten,
        "before-release-frame-write" => BeforeReleaseFrameWrite,
        "before-release-unlock" => BeforeReleaseUnlock,
        "before-break-unlock" => BeforeBreakUnlock,
        "repository-lock-acquired" => RepositoryLockAcquired,
        "after-run-lease-check" => AfterRunLeaseCheck,
        _ => panic!("unknown phase"),
    }
}

#[cfg(feature = "lease-test-support")]
struct PauseAt(workspace_runtime::repository_leases::RepositoryLeaseTestPhase);

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for PauseAt {
    fn reached(&self, phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {
        if phase != self.0 {
            return;
        }
        println!("phase:{}", phase_name(phase));
        std::io::stdout().flush().unwrap();
        let mut byte = [0];
        std::io::stdin().read_exact(&mut byte).unwrap();
    }
}

#[cfg(feature = "lease-test-support")]
fn crash_child(
    path: &std::path::Path,
    phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    action: &str,
) {
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(path).unwrap(),
            path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let backend = lease_backend(scope, path).with_test_hook(Arc::new(PauseAt(phase)));
    match action {
        CHILD_ACQUIRE => {
            let _permit = backend.try_acquire(request(path)).unwrap();
        }
        CHILD_RELEASE => {
            let permit = backend.try_acquire(request(path)).unwrap();
            permit.release().unwrap();
        }
        CHILD_BREAK => {
            let permit = backend.try_acquire(request(path)).unwrap();
            backend.break_lease(permit.grant()).unwrap();
        }
        _ => panic!("unknown child action"),
    }
}

#[cfg(feature = "lease-test-support")]
fn crash_child_at(
    test_name: &str,
    path: &std::path::Path,
    phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    action: &str,
) -> ChildGuard {
    let child = Command::new(std::env::current_exe().unwrap())
        .arg(test_name)
        .arg("--exact")
        .arg("--nocapture")
        .env(CHILD_PATH, path)
        .env(CHILD_PHASE, phase_name(phase))
        .env(CHILD_ACTION, action)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    ChildGuard { child, stdout: None, finished: false }
}

#[cfg(feature = "lease-test-support")]
fn wait_phase(
    child: &mut ChildGuard,
    phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
) {
    let stdout = child.child.stdout.take().unwrap();
    let mut reader = std::io::BufReader::new(stdout);
    let mut line = String::new();
    let expected = format!("phase:{}", phase_name(phase));
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        line.clear();
        if reader.read_line(&mut line).unwrap() > 0 && line.trim() == expected {
            return;
        }
    }
    panic!("child did not pause at {expected}");
}

#[cfg(feature = "lease-test-support")]
fn kill_reap(child: &mut ChildGuard) {
    child.child.kill().unwrap();
    child.child.wait().unwrap();
    child.finished = true;
}

fn wait_ready(child: &mut ChildGuard) {
    let stdout = child.child.stdout.take().unwrap();
    let mut reader = std::io::BufReader::new(stdout);
    let mut line = String::new();
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        line.clear();
        if std::io::BufRead::read_line(&mut reader, &mut line).unwrap() > 0
            && line.trim() == "ready"
        {
            child.stdout = Some(reader);
            return;
        }
    }
    panic!("child did not publish its lease");
}

fn child_hold(path: &std::path::Path) {
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(path).unwrap(),
            path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let backend = lease_backend(scope, path);
    let permit = backend.try_acquire(request(path)).unwrap();
    println!("ready");
    use std::io::{Read, Write};
    std::io::stdout().flush().unwrap();
    let mut release = [0];
    std::io::stdin().read_exact(&mut release).unwrap();
    permit.release().unwrap();
}

fn lease_backend(
    scope: Arc<RepositoryScope>,
    path: &std::path::Path,
) -> RepositoryLocalLeaseBackend {
    RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(path).unwrap())).unwrap()
}

fn request(path: &std::path::Path) -> RepositoryLeaseAcquire {
    let holder = RepositoryLeaseHolder::new(
        LeaseId::from_hex(LEASE_ID).unwrap(),
        "agent".to_owned(),
        "task".to_owned(),
    )
    .unwrap();
    RepositoryLeaseAcquire::new(
        git_engine::repository_identity(path.to_str().unwrap()).unwrap(),
        path.to_path_buf(),
        holder,
    )
    .unwrap()
}

#[cfg(feature = "lease-test-support")]
fn current_status(
    backend: &RepositoryLocalLeaseBackend,
    path: &std::path::Path,
) -> LeaseTestResult<agents::RepositoryLeaseStatus> {
    let repository =
        path.to_str().ok_or_else(|| std::io::Error::other("repository path is not UTF-8"))?;
    let common = git_engine::repository_identity(repository)?;
    let inspected = backend.inspect(&common)?.status();
    let current = backend
        .current_record()?
        .ok_or_else(|| std::io::Error::other("repository lease record missing"))?
        .status();
    assert_eq!(inspected, current);
    Ok(current)
}

#[cfg(feature = "lease-test-support")]
#[test]
fn stale_stored_device_is_foreign_and_auto_repairs() -> LeaseTestResult<()> {
    let (_root, scope, path) = setup();
    let original = lease_backend(scope.clone(), &path);
    original.try_acquire(request(&path))?.release()?;
    drop(original);
    change_lease_device_records(&path)?;

    let backend = lease_backend(scope, &path);
    assert_eq!(
        backend.repair(true)?.diagnosis,
        workspace_runtime::repository_leases::RepositoryLeaseDiagnosis::Foreign
    );
    let permit = backend.try_acquire(request(&path))?;
    assert_eq!(current_status(&backend, &path)?, agents::RepositoryLeaseStatus::Active);
    let publication = permit.enter_publication()?;
    publication.checkpoint()?;
    drop(publication);
    permit.release()?;
    assert_eq!(current_status(&backend, &path)?, agents::RepositoryLeaseStatus::Released);
    Ok(())
}

#[test]
fn two_process_linked_worktrees_have_one_permit_and_one_typed_refusal() {
    if let Some(path) = std::env::var_os(CHILD_PATH) {
        child_hold(std::path::Path::new(&path));
        return;
    }
    let (_root, scope, path) = setup();
    let linked = linked_worktree(&path, "linked");
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&linked).unwrap(),
            &linked,
            GrantSource::UserDialog,
        )
        .unwrap();
    let mut child = child(
        "repository_leases::two_process_linked_worktrees_have_one_permit_and_one_typed_refusal",
        &linked,
    );
    wait_ready(&mut child);
    let contender = lease_backend(scope, &path);
    let outcomes = [
        true,
        matches!(
            contender.try_acquire(request(&path)),
            Err(LeaseError::RepositoryLeaseOccupied { .. })
        ),
    ];
    assert_eq!(outcomes.len(), 2);
    assert!(outcomes.into_iter().filter(|outcome| *outcome).count() == 2);
    child.child.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    let status = child.child.wait().unwrap();
    let mut output = String::new();
    child.stdout.take().unwrap().read_to_string(&mut output).unwrap();
    assert!(status.success(), "{output}");
    child.finished = true;
}

#[test]
fn separate_scope_recognizes_released_lease_from_another_worktree_without_repair() {
    let (_root, _, path) = setup();
    let worktree_a = linked_worktree(&path, "linked-a");
    let worktree_b = linked_worktree(&path, "linked-b");
    let scope_a = Arc::new(RepositoryScope::default());
    scope_a
        .grant_repository_identity(
            repository_identity_from_directory(&worktree_a).unwrap(),
            &worktree_a,
            GrantSource::UserDialog,
        )
        .unwrap();
    let backend_a = lease_backend(scope_a, &worktree_a);
    let first = backend_a.try_acquire(request(&worktree_a)).unwrap();
    let first_fence = first.grant().record().fence().get();
    first.release().unwrap();

    let scope_b = Arc::new(RepositoryScope::default());
    scope_b
        .grant_repository_identity(
            repository_identity_from_directory(&worktree_b).unwrap(),
            &worktree_b,
            GrantSource::UserDialog,
        )
        .unwrap();
    let backend_b = lease_backend(scope_b, &worktree_b);
    let common = git_engine::repository_identity(worktree_b.to_str().unwrap()).unwrap();
    let control = common.join("gitvane-lease-control");
    let before = std::fs::metadata(&control).unwrap();
    assert_eq!(
        backend_b.repair(true).unwrap().diagnosis,
        workspace_runtime::repository_leases::RepositoryLeaseDiagnosis::Healthy
    );
    let repair = backend_b.repair(false).unwrap();
    assert!(!repair.repaired);
    let successor = backend_b.try_acquire(request(&worktree_b)).unwrap();
    let after = std::fs::metadata(&control).unwrap();
    assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
    assert!(successor.grant().record().fence().get() > first_fence);
    successor.release().unwrap();
}

#[test]
fn sigkill_reap_allows_explicit_retry_with_higher_fence_within_four_seconds() {
    if let Some(path) = std::env::var_os(CHILD_PATH) {
        child_hold(std::path::Path::new(&path));
        return;
    }
    let (_root, scope, path) = setup();
    let mut child = child(
        "repository_leases::sigkill_reap_allows_explicit_retry_with_higher_fence_within_four_seconds",
        &path,
    );
    wait_ready(&mut child);
    let contender = lease_backend(scope, &path);
    assert!(matches!(
        contender.try_acquire(request(&path)),
        Err(LeaseError::RepositoryLeaseOccupied { .. })
    ));
    child.child.kill().unwrap();
    child.child.wait().unwrap();
    child.finished = true;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match contender.try_acquire(request(&path)) {
            Ok(permit) => {
                assert!(permit.grant().record().fence().get() > 1);
                permit.release().unwrap();
                break;
            }
            Err(LeaseError::RepositoryLeaseOccupied { .. }) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("retry refused: {error}"),
        }
    }
}

#[test]
fn break_is_pending_during_publication_and_fences_later_entry() {
    let (_root, scope, path) = setup();
    let first = lease_backend(scope.clone(), &path);
    let second = lease_backend(scope, &path);
    let permit = first.try_acquire(request(&path)).unwrap();
    let publication = permit.enter_publication().unwrap();
    assert!(matches!(
        second.break_lease(permit.grant()),
        Err(LeaseError::RepositoryLeasePending { .. })
    ));
    publication.checkpoint().unwrap();
    drop(publication);
    second.break_lease(permit.grant()).unwrap();
    assert!(matches!(permit.enter_publication(), Err(LeaseError::RepositoryLeaseFenced { .. })));
}

#[test]
fn revoked_admission_refuses_before_a_new_lease_is_opened() {
    let (_root, scope, path) = setup();
    let identity = repository_identity_from_directory(&path).unwrap();
    let backend = lease_backend(scope.clone(), &path);
    scope.remove_repository_grant(identity.as_str()).unwrap();
    assert!(matches!(backend.try_acquire(request(&path)), Err(LeaseError::AuthorityRefused)));
}

#[test]
fn revoked_release_reports_failure_closes_record_and_advances_fence() {
    let (_root, scope, path) = setup();
    let backend = lease_backend(scope.clone(), &path);
    let permit = backend.try_acquire(request(&path)).unwrap();
    let first_fence = permit.grant().record().fence().get();
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.remove_repository_grant(identity.as_str()).unwrap();
    assert!(matches!(permit.release(), Err(LeaseError::AuthorityRefused)));
    let successor_scope = Arc::new(RepositoryScope::default());
    successor_scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let successor_backend = lease_backend(successor_scope, &path);
    assert_eq!(
        successor_backend.current_record().unwrap().unwrap().status(),
        agents::RepositoryLeaseStatus::Released
    );
    let successor = successor_backend.try_acquire(request(&path)).unwrap();
    assert!(successor.grant().record().fence().get() > first_fence);
    assert_eq!(successor.grant().record().status(), agents::RepositoryLeaseStatus::Active);
}

#[test]
fn retained_backend_refuses_a_swapped_common_directory_without_replacement_writes() {
    let (root, scope, path) = setup();
    let request = request(&path);
    let backend = lease_backend(scope, &path);
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    let retained = root.path().join("retained-common-directory");
    let marker = b"foreign replacement directory bytes";
    std::fs::rename(&common, &retained).unwrap();
    std::fs::create_dir(&common).unwrap();
    std::fs::write(common.join("marker"), marker).unwrap();

    assert!(matches!(backend.try_acquire(request), Err(LeaseError::AuthorityRefused)));
    assert_eq!(std::fs::read(common.join("marker")).unwrap(), marker);
    assert!(!common.join("gitvane-lease.lock").exists());
    assert!(!common.join("gitvane-lease-control").exists());
}

#[test]
fn revoked_admission_refuses_publication_entry_and_checkpoint_without_control_writes() {
    let (_root, scope, path) = setup();
    let backend = lease_backend(scope.clone(), &path);
    let permit = backend.try_acquire(request(&path)).unwrap();
    let control = git_engine::repository_identity(path.to_str().unwrap())
        .unwrap()
        .join("gitvane-lease-control");
    let before_entry = std::fs::read(&control).unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.remove_repository_grant(identity.as_str()).unwrap();
    assert!(matches!(permit.enter_publication(), Err(LeaseError::AuthorityRefused)));
    assert_eq!(std::fs::read(&control).unwrap(), before_entry);

    let (_root, scope, path) = setup();
    let backend = lease_backend(scope.clone(), &path);
    let permit = backend.try_acquire(request(&path)).unwrap();
    let publication = permit.enter_publication().unwrap();
    let control = git_engine::repository_identity(path.to_str().unwrap())
        .unwrap()
        .join("gitvane-lease-control");
    let before_checkpoint = std::fs::read(&control).unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.remove_repository_grant(identity.as_str()).unwrap();
    assert!(matches!(publication.checkpoint(), Err(LeaseError::AuthorityRefused)));
    assert_eq!(std::fs::read(&control).unwrap(), before_checkpoint);
}

#[test]
fn symlinked_control_record_refuses_and_preserves_foreign_bytes() {
    let (root, scope, path) = setup();
    let foreign = root.path().join("foreign-record");
    std::fs::write(&foreign, b"foreign bytes").unwrap();
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    std::os::unix::fs::symlink(&foreign, common.join("gitvane-lease-control")).unwrap();
    let backend = lease_backend(scope, &path);
    assert!(matches!(backend.try_acquire(request(&path)), Err(LeaseError::StateUnavailable)));
    assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign bytes");
}

#[test]
fn symlinked_lock_refuses_and_preserves_foreign_bytes() {
    let (root, scope, path) = setup();
    let foreign = root.path().join("foreign-lock");
    std::fs::write(&foreign, b"foreign bytes").unwrap();
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    std::os::unix::fs::symlink(&foreign, common.join("gitvane-lease.lock")).unwrap();
    let backend = lease_backend(scope, &path);
    assert!(matches!(backend.try_acquire(request(&path)), Err(LeaseError::StateUnavailable)));
    assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign bytes");
}

#[test]
fn replaced_established_control_refuses_and_preserves_foreign_bytes() {
    let (root, scope, path) = setup();
    let permit = lease_backend(scope.clone(), &path).try_acquire(request(&path)).unwrap();
    permit.release().unwrap();
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    let control = common.join("gitvane-lease-control");
    std::fs::remove_file(&control).unwrap();
    std::fs::write(&control, FOREIGN_CONTROL_BYTES).unwrap();
    let result = lease_backend(scope, &path).try_acquire(request(&path));
    assert!(
        matches!(result, Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })),
        "unexpected acquisition error: {:?}",
        result.err()
    );
    assert_eq!(std::fs::read(&control).unwrap(), FOREIGN_CONTROL_BYTES);
    assert!(root.path().exists());
}

#[cfg(feature = "lease-test-support")]
fn retry_after_crash(
    scope: Arc<RepositoryScope>,
    path: &std::path::Path,
) -> Result<u64, LeaseError> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match lease_backend(scope.clone(), path).try_acquire(request(path)) {
            Ok(permit) => {
                let fence = permit.grant().record().fence().get();
                permit.release().unwrap();
                return Ok(fence);
            }
            Err(LeaseError::RepositoryLeaseOccupied { .. }) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(feature = "lease-test-support")]
fn assert_typed_refusal(error: LeaseError) {
    assert!(matches!(
        error,
        LeaseError::StateUnavailable | LeaseError::RepositoryLeaseMalformedControlRecord { .. }
    ));
}

#[cfg(feature = "lease-test-support")]
fn kill_at_phase(
    test_name: &str,
    path: &std::path::Path,
    phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    action: &str,
) {
    let mut child = crash_child_at(test_name, path, phase, action);
    wait_phase(&mut child, phase);
    kill_reap(&mut child);
}

#[cfg(feature = "lease-test-support")]
#[test]
fn successor_contention_during_establishment_does_not_name_released_predecessor() {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::RepositoryLockAcquired;

    if let (Some(path), Some(phase), Some(action)) = (
        std::env::var_os(CHILD_PATH),
        std::env::var_os(CHILD_PHASE),
        std::env::var_os(CHILD_ACTION),
    ) {
        crash_child(
            std::path::Path::new(&path),
            phase_from_name(phase.to_str().unwrap()),
            action.to_str().unwrap(),
        );
        return;
    }

    let (_root, scope, path) = setup();
    let predecessor = lease_backend(scope.clone(), &path);
    predecessor.try_acquire(request(&path)).unwrap().release().unwrap();
    let mut successor = crash_child_at(
        "repository_leases::successor_contention_during_establishment_does_not_name_released_predecessor",
        &path,
        RepositoryLockAcquired,
        CHILD_ACQUIRE,
    );
    wait_phase(&mut successor, RepositoryLockAcquired);
    assert!(matches!(
        lease_backend(scope, &path).try_acquire(request(&path)),
        Err(LeaseError::Occupied)
    ));
    kill_reap(&mut successor);
}

#[cfg(feature = "lease-test-support")]
#[test]
fn self_exec_initialization_crash_matrix_recovers_or_refuses_without_reset() {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::*;
    if let (Some(path), Some(phase), Some(action)) = (
        std::env::var_os(CHILD_PATH),
        std::env::var_os(CHILD_PHASE),
        std::env::var_os(CHILD_ACTION),
    ) {
        crash_child(
            std::path::Path::new(&path),
            phase_from_name(phase.to_str().unwrap()),
            action.to_str().unwrap(),
        );
        return;
    }

    let required_recovery = [
        BeforeLockCreate,
        NoControlFileSyncedBeforeDirectorySync,
        NoControlWritten,
        ControlBoundFileSyncedBeforeDirectorySync,
        ControlBoundWritten,
        ControlWritten,
        EstablishedWritten,
    ];
    let may_refuse = [
        LockCreated,
        NoControlSlotWrittenBeforeFileSync,
        ControlCreated,
        ControlBoundSlotWrittenBeforeFileSync,
        ControlHeaderFrameWrittenBeforeFileSync,
        EstablishedSlotWrittenBeforeFileSync,
        EstablishedFileSyncedBeforeDirectorySync,
    ];
    assert_eq!(required_recovery.len() + may_refuse.len(), 14);

    for phase in required_recovery {
        let (_root, scope, path) = setup();
        kill_at_phase(
            "repository_leases::self_exec_initialization_crash_matrix_recovers_or_refuses_without_reset",
            &path,
            phase,
            CHILD_ACQUIRE,
        );
        let fence = retry_after_crash(scope, &path).unwrap();
        let minimum = if phase == EstablishedWritten { 2 } else { 1 };
        assert!(fence >= minimum, "{} reset fence to {fence}", phase_name(phase));
    }

    for phase in may_refuse {
        let (_root, scope, path) = setup();
        kill_at_phase(
            "repository_leases::self_exec_initialization_crash_matrix_recovers_or_refuses_without_reset",
            &path,
            phase,
            CHILD_ACQUIRE,
        );
        match retry_after_crash(scope.clone(), &path) {
            Ok(fence) => assert!(fence >= 1, "{} reset fence", phase_name(phase)),
            Err(error) => {
                assert_typed_refusal(error);
                assert_typed_refusal(retry_after_crash(scope, &path).unwrap_err());
            }
        }
    }
}

#[cfg(feature = "lease-test-support")]
#[test]
fn self_exec_transition_crash_matrix_advances_without_foreign_reset() {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::*;
    if let (Some(path), Some(phase), Some(action)) = (
        std::env::var_os(CHILD_PATH),
        std::env::var_os(CHILD_PHASE),
        std::env::var_os(CHILD_ACTION),
    ) {
        crash_child(
            std::path::Path::new(&path),
            phase_from_name(phase.to_str().unwrap()),
            action.to_str().unwrap(),
        );
        return;
    }

    let inactive =
        [BeforeInactiveFrameWrite, InactiveFrameWrittenBeforeFileSync, InactiveFrameWritten];
    assert_eq!(inactive.len(), 3);
    for phase in inactive {
        let (_root, scope, path) = setup();
        lease_backend(scope.clone(), &path).try_acquire(request(&path)).unwrap().release().unwrap();
        kill_at_phase(
            "repository_leases::self_exec_transition_crash_matrix_advances_without_foreign_reset",
            &path,
            phase,
            CHILD_ACQUIRE,
        );
        assert!(retry_after_crash(scope, &path).unwrap() >= 2, "{} reset fence", phase_name(phase));
    }

    for (phase, action) in [(BeforeReleaseUnlock, CHILD_RELEASE), (BeforeBreakUnlock, CHILD_BREAK)]
    {
        let (_root, scope, path) = setup();
        kill_at_phase(
            "repository_leases::self_exec_transition_crash_matrix_advances_without_foreign_reset",
            &path,
            phase,
            action,
        );
        assert!(retry_after_crash(scope, &path).unwrap() >= 2, "{} reset fence", phase_name(phase));
    }
}
