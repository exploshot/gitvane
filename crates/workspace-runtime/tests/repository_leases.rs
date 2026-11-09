#![cfg(unix)]

use agents::{
    LeaseError, LeaseId, PublicationPermit, RepositoryLeaseAcquire, RepositoryLeaseBackend,
    RepositoryLeaseHolder, RepositoryLeasePermit,
};
#[cfg(feature = "lease-test-support")]
use sha2::{Digest, Sha256};
#[cfg(feature = "lease-test-support")]
use std::io::BufRead;
use std::io::{Read, Write};
#[cfg(feature = "lease-test-support")]
use std::os::unix::fs::FileExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
#[cfg(feature = "lease-test-support")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use workspace_runtime::repository_leases::RepositoryLocalLeaseBackend;
use workspace_runtime::repository_leases::select_journal_slots_for_test;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
#[cfg(feature = "lease-test-support")]
const LOCK_SLOT_SIZE: usize = 2048;
#[cfg(feature = "lease-test-support")]
const CONTROL_HEADER_SIZE: usize = 512;
#[cfg(feature = "lease-test-support")]
const LENGTH_SIZE: usize = size_of::<u32>();
#[cfg(feature = "lease-test-support")]
const DIGEST_SIZE: usize = 32;

#[cfg(feature = "lease-test-support")]
type LeaseTestResult<T> = Result<T, Box<dyn std::error::Error>>;

#[cfg(feature = "lease-test-support")]
fn change_stored_devices(value: &mut serde_json::Value) -> LeaseTestResult<usize> {
    match value {
        serde_json::Value::Object(fields)
            if fields.contains_key("dev") && fields.contains_key("ino") =>
        {
            let device = fields
                .get_mut("dev")
                .ok_or_else(|| std::io::Error::other("lease device missing"))?;
            let previous = device
                .as_u64()
                .ok_or_else(|| std::io::Error::other("lease device is not an integer"))?;
            *device = serde_json::Value::from(previous.wrapping_add(1));
            Ok(1)
        }
        serde_json::Value::Object(fields) => {
            let mut changed = 0;
            for child in fields.values_mut() {
                changed += change_stored_devices(child)?;
            }
            Ok(changed)
        }
        _ => Ok(0),
    }
}

#[cfg(feature = "lease-test-support")]
fn rewrite_stored_devices(
    file: &std::fs::File,
    offset: usize,
    size: usize,
    expected_identities: usize,
) -> LeaseTestResult<()> {
    let mut bytes = vec![0; size];
    file.read_exact_at(&mut bytes, u64::try_from(offset)?)?;
    let length = usize::try_from(u32::from_be_bytes(bytes[..LENGTH_SIZE].try_into()?))?;
    assert!(length <= size - LENGTH_SIZE - DIGEST_SIZE);
    let end = LENGTH_SIZE + length;
    let payload = &bytes[LENGTH_SIZE..end];
    assert_eq!(&bytes[end..end + DIGEST_SIZE], Sha256::digest(payload).as_slice());
    let mut value: serde_json::Value = serde_json::from_slice(payload)?;
    assert_eq!(change_stored_devices(&mut value)?, expected_identities);
    let payload = serde_json::to_vec(&value)?;
    assert!(payload.len() <= size - LENGTH_SIZE - DIGEST_SIZE);
    let mut rewritten = vec![0; size];
    rewritten[..LENGTH_SIZE].copy_from_slice(&u32::try_from(payload.len())?.to_be_bytes());
    rewritten[LENGTH_SIZE..LENGTH_SIZE + payload.len()].copy_from_slice(&payload);
    rewritten[LENGTH_SIZE + payload.len()..LENGTH_SIZE + payload.len() + DIGEST_SIZE]
        .copy_from_slice(&Sha256::digest(&payload));
    file.write_all_at(&rewritten, u64::try_from(offset)?)?;
    Ok(())
}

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

#[test]
fn journal_slot_io_error_refuses_stale_slot_while_malformed_slot_recovers() {
    let older = serde_json::json!({ "sequence": 1 });
    let newer = serde_json::json!({ "sequence": 2 });
    let malformed =
        LeaseError::RepositoryLeaseMalformedControlRecord { reason: "torn journal slot" };

    assert!(matches!(
        select_journal_slots_for_test(Ok(older.clone()), Err(LeaseError::StateUnavailable)),
        Err(LeaseError::StateUnavailable)
    ));
    assert!(matches!(
        select_journal_slots_for_test(Err(LeaseError::StateUnavailable), Ok(newer.clone())),
        Err(LeaseError::StateUnavailable)
    ));
    assert_eq!(
        select_journal_slots_for_test(Ok(older.clone()), Err(malformed.clone())).unwrap(),
        older
    );
    assert_eq!(select_journal_slots_for_test(Err(malformed), Ok(newer.clone())).unwrap(), newer);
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
        BeforeDropReleaseFrameWrite => "before-drop-release-frame-write",
        BeforeReleaseUnlock => "before-release-unlock",
        BeforeBreakUnlock => "before-break-unlock",
        RepositoryLockAcquired => "repository-lock-acquired",
        BeforeRotationRegularCheck => "rotation-file-checked",
        BeforeRotationFileId => "rotation-file-identified",
        BeforeRotationControlId => "rotation-control-identified",
        BeforeRotationSlotWrite => "rotation-slot-written",
        BeforeRotationFileSync => "rotation-file-synced",
        BeforeRotationRename => "rotation-rename",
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
        "before-drop-release-frame-write" => BeforeDropReleaseFrameWrite,
        "before-release-unlock" => BeforeReleaseUnlock,
        "before-break-unlock" => BeforeBreakUnlock,
        "repository-lock-acquired" => RepositoryLockAcquired,
        "rotation-file-checked" => BeforeRotationRegularCheck,
        "rotation-file-identified" => BeforeRotationFileId,
        "rotation-control-identified" => BeforeRotationControlId,
        "rotation-slot-written" => BeforeRotationSlotWrite,
        "rotation-file-synced" => BeforeRotationFileSync,
        "rotation-rename" => BeforeRotationRename,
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
        backend.diagnose()?,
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

#[cfg(feature = "lease-test-support")]
#[test]
fn byte_identical_control_replacement_with_different_inode_is_malformed() -> LeaseTestResult<()> {
    let (_root, scope, path) = setup();
    let original = lease_backend(scope.clone(), &path);
    original.try_acquire(request(&path))?.release()?;
    drop(original);

    let repository =
        path.to_str().ok_or_else(|| std::io::Error::other("repository path is not UTF-8"))?;
    let common = git_engine::repository_identity(repository)?;
    let control = common.join("gitvane-lease-control");
    let retained = std::fs::File::open(&control)?;
    let original_ino = retained.metadata()?.ino();
    let bytes = std::fs::read(&control)?;
    std::fs::remove_file(&control)?;
    std::fs::write(&control, bytes)?;
    assert_ne!(original_ino, std::fs::metadata(&control)?.ino());

    let backend = lease_backend(scope, &path);
    assert!(matches!(
        backend.inspect(&common),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    assert!(matches!(
        backend.current_record(),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    assert!(matches!(
        backend.try_acquire(request(&path)),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    Ok(())
}

#[test]
fn repository_backends_contend_and_successor_fence_advances() {
    let (_root, scope, path) = setup();
    let first = lease_backend(scope.clone(), &path);
    let second = lease_backend(scope, &path);
    let permit = first.try_acquire(request(&path)).unwrap();
    assert!(matches!(
        second.try_acquire(request(&path)),
        Err(LeaseError::RepositoryLeaseOccupied { .. })
    ));
    let first_fence = permit.grant().record().fence().get();
    permit.release().unwrap();
    let successor = second.try_acquire(request(&path)).unwrap();
    assert!(successor.grant().record().fence().get() > first_fence);
}

#[test]
fn abandoned_permit_unlocks_with_retained_descriptor() {
    let (_root, scope, path) = setup();
    let backend = lease_backend(scope, &path);
    let permit = backend.try_acquire(request(&path)).unwrap();
    let fence = permit.grant().record().fence().get();
    let retained = permit.in_process_handoff().unwrap();
    drop(permit);
    let successor = backend.try_acquire(request(&path)).unwrap();
    assert!(successor.grant().record().fence().get() > fence);
    successor.release().unwrap();
    drop(retained);
}

#[test]
fn dropped_owner_fences_inherited_publication_and_closes_record() {
    let (_root, scope, path) = setup();
    let backend = lease_backend(scope, &path);
    let owner = backend.try_acquire(request(&path)).unwrap();
    let handoff = owner.in_process_handoff().unwrap();
    let inherited =
        backend.inherit(handoff.descriptor(), handoff.fence(), handoff.common()).unwrap();
    assert!(inherited.enter_publication().unwrap().checkpoint().is_ok());
    drop(owner);
    assert_eq!(
        backend.current_record().unwrap().unwrap().status(),
        agents::RepositoryLeaseStatus::Released
    );
    assert!(matches!(inherited.enter_publication(), Err(LeaseError::RepositoryLeaseFenced { .. })));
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
        backend_b.diagnose().unwrap(),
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

#[cfg(feature = "lease-test-support")]
struct RejectRotationAt(workspace_runtime::repository_leases::RepositoryLeaseTestPhase);

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for RejectRotationAt {
    fn reached(&self, _phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {}

    fn rotation_failure(
        &self,
        phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    ) -> Option<LeaseError> {
        (phase == self.0).then_some(LeaseError::StateUnavailable)
    }
}

#[cfg(feature = "lease-test-support")]
#[test]
fn failed_lock_rotation_removes_temporary_file_at_every_pre_rename_step() {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::*;
    const ROTATION_TEMP_PREFIX: &str = "gitvane-lease-rotating-";
    const FAILURE_PHASES: [workspace_runtime::repository_leases::RepositoryLeaseTestPhase; 6] = [
        BeforeRotationRegularCheck,
        BeforeRotationFileId,
        BeforeRotationControlId,
        BeforeRotationSlotWrite,
        BeforeRotationFileSync,
        BeforeRotationRename,
    ];
    for phase in FAILURE_PHASES {
        let (_root, scope, path) = setup();
        let backend = lease_backend(scope.clone(), &path);
        let breaker = lease_backend(scope, &path).with_test_hook(Arc::new(RejectRotationAt(phase)));
        let permit = backend.try_acquire(request(&path)).unwrap();
        assert!(matches!(breaker.break_lease(permit.grant()), Err(LeaseError::StateUnavailable)));
        let lease_directory = git2::Repository::open(&path).unwrap().path().to_path_buf();
        let leftovers: Vec<_> = std::fs::read_dir(&lease_directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().starts_with(ROTATION_TEMP_PREFIX))
            .collect();
        assert!(leftovers.is_empty(), "orphaned rotation file after {phase:?}: {leftovers:?}");
    }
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

#[cfg(feature = "lease-test-support")]
struct RejectReleaseFrame;

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for RejectReleaseFrame {
    fn reached(&self, _phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {}

    fn release_failure(
        &self,
        phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    ) -> Option<LeaseError> {
        (phase
            == workspace_runtime::repository_leases::RepositoryLeaseTestPhase::BeforeReleaseFrameWrite)
            .then_some(LeaseError::StateUnavailable)
    }
}

#[cfg(feature = "lease-test-support")]
struct ObserveDropReleaseFailure(Arc<AtomicUsize>);

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for ObserveDropReleaseFailure {
    fn reached(&self, _phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {}

    fn release_failure(
        &self,
        phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase,
    ) -> Option<LeaseError> {
        (phase
            == workspace_runtime::repository_leases::RepositoryLeaseTestPhase::BeforeDropReleaseFrameWrite)
            .then_some(LeaseError::StateUnavailable)
    }

    fn drop_release_failure(&self, _error: &LeaseError) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(feature = "lease-test-support")]
struct FailDropUnlocks(Arc<AtomicUsize>);

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for FailDropUnlocks {
    fn reached(&self, _phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {}

    fn drop_unlock_failure(&self) -> Option<LeaseError> {
        Some(LeaseError::StateUnavailable)
    }

    fn drop_unlock_report(&self, _error: &LeaseError) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(feature = "lease-test-support")]
#[test]
fn dropped_permit_reports_each_unlock_failure_with_a_handoff_descriptor() {
    let (_root, scope, path) = setup();
    let diagnostics = Arc::new(AtomicUsize::new(0));
    let backend =
        lease_backend(scope, &path).with_test_hook(Arc::new(FailDropUnlocks(diagnostics.clone())));
    let permit = backend.try_acquire(request(&path)).unwrap();
    let handoff = permit.in_process_handoff().unwrap();

    drop(permit);

    assert_eq!(diagnostics.load(Ordering::SeqCst), 2);
    assert!(matches!(backend.try_acquire(request(&path)), Err(LeaseError::Occupied)));
    drop(handoff);
}

#[cfg(feature = "lease-test-support")]
#[test]
fn dropped_publication_permit_reports_its_unlock_failure() {
    let (_root, scope, path) = setup();
    let diagnostics = Arc::new(AtomicUsize::new(0));
    let backend =
        lease_backend(scope, &path).with_test_hook(Arc::new(FailDropUnlocks(diagnostics.clone())));
    let permit = backend.try_acquire(request(&path)).unwrap();
    let publication = permit.enter_publication().unwrap();

    drop(publication);

    assert_eq!(diagnostics.load(Ordering::SeqCst), 1);
}

#[cfg(feature = "lease-test-support")]
#[test]
fn dropped_permit_reports_release_record_failure() {
    let (_root, scope, path) = setup();
    let diagnostics = Arc::new(AtomicUsize::new(0));
    let backend = lease_backend(scope, &path)
        .with_test_hook(Arc::new(ObserveDropReleaseFailure(diagnostics.clone())));
    let permit = backend.try_acquire(request(&path)).unwrap();

    drop(permit);

    assert_eq!(diagnostics.load(Ordering::SeqCst), 1);
    assert_eq!(
        backend.current_record().unwrap().unwrap().status(),
        agents::RepositoryLeaseStatus::Active
    );

    let (_root, scope, path) = setup();
    let diagnostics = Arc::new(AtomicUsize::new(0));
    let backend = lease_backend(scope, &path)
        .with_test_hook(Arc::new(ObserveDropReleaseFailure(diagnostics.clone())));
    backend.try_acquire(request(&path)).unwrap().release().unwrap();
    assert_eq!(diagnostics.load(Ordering::SeqCst), 0);
}

#[cfg(feature = "lease-test-support")]
#[test]
fn revoked_release_reports_validation_when_record_write_needs_reconciliation() {
    let (_root, scope, path) = setup();
    let backend = lease_backend(scope.clone(), &path).with_test_hook(Arc::new(RejectReleaseFrame));
    let permit = backend.try_acquire(request(&path)).unwrap();
    let first_fence = permit.grant().record().fence().get();
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.remove_repository_grant(identity.as_str()).unwrap();

    assert!(matches!(permit.release(), Err(LeaseError::AuthorityRefused)));

    let successor_scope = Arc::new(RepositoryScope::default());
    successor_scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let successor_backend = lease_backend(successor_scope, &path);
    let record = successor_backend.current_record().unwrap().unwrap();
    assert_eq!(record.status(), agents::RepositoryLeaseStatus::Released);
    assert_eq!(record.fence().get(), first_fence);
    let successor = successor_backend.try_acquire(request(&path)).unwrap();
    assert!(successor.grant().record().fence().get() > first_fence);
}

#[test]
fn substituted_admission_refuses_before_creating_lease_files() {
    let (_root, scope, path) = setup();
    let backend = lease_backend(scope, &path);
    let moved = path.with_extension("substituted");
    std::fs::rename(&path, &moved).unwrap();
    assert!(matches!(backend.try_acquire(request(&moved)), Err(LeaseError::AuthorityRefused)));
    assert!(!moved.join(".git").join("gitvane-lease.lock").exists());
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
fn missing_established_control_refuses_without_resetting_the_lock_state() {
    let (_root, scope, path) = setup();
    let first = lease_backend(scope.clone(), &path).try_acquire(request(&path)).unwrap();
    first.release().unwrap();
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    std::fs::remove_file(common.join("gitvane-lease-control")).unwrap();
    assert!(matches!(
        lease_backend(scope, &path).try_acquire(request(&path)),
        Err(LeaseError::StateUnavailable | LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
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

#[test]
fn truncated_established_control_refuses_and_preserves_foreign_bytes() {
    let (_root, scope, path) = setup();
    let permit = lease_backend(scope.clone(), &path).try_acquire(request(&path)).unwrap();
    permit.release().unwrap();
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    let control = common.join("gitvane-lease-control");
    let original = std::fs::metadata(&control).unwrap();
    std::fs::write(&control, FOREIGN_CONTROL_BYTES).unwrap();
    let truncated = std::fs::metadata(&control).unwrap();
    assert_eq!((original.dev(), original.ino()), (truncated.dev(), truncated.ino()));
    let result = lease_backend(scope, &path).try_acquire(request(&path));
    assert!(
        matches!(result, Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })),
        "unexpected acquisition error: {:?}",
        result.err()
    );
    assert_eq!(std::fs::read(&control).unwrap(), FOREIGN_CONTROL_BYTES);
}

#[test]
fn distinct_inode_established_control_refuses_and_preserves_foreign_bytes() {
    let (_root, scope, path) = setup();
    let permit = lease_backend(scope.clone(), &path).try_acquire(request(&path)).unwrap();
    permit.release().unwrap();
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    let control = common.join("gitvane-lease-control");
    let original = std::fs::File::open(&control).unwrap();
    let original_metadata = original.metadata().unwrap();
    std::fs::remove_file(&control).unwrap();
    std::fs::write(&control, FOREIGN_CONTROL_BYTES).unwrap();
    let replacement = std::fs::metadata(&control).unwrap();
    assert_ne!(
        (original_metadata.dev(), original_metadata.ino()),
        (replacement.dev(), replacement.ino())
    );
    let result = lease_backend(scope, &path).try_acquire(request(&path));
    assert!(
        matches!(result, Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })),
        "unexpected acquisition error: {:?}",
        result.err()
    );
    assert_eq!(std::fs::read(&control).unwrap(), FOREIGN_CONTROL_BYTES);
    drop(original);
}

#[test]
fn substituted_directory_refuses_before_lease_io() {
    let (_root, scope, path) = setup();
    let backend = lease_backend(scope, &path);
    let replacement = path.with_extension("replacement");
    std::fs::rename(&path, &replacement).unwrap();
    assert!(matches!(
        backend.try_acquire(request(&replacement)),
        Err(LeaseError::AuthorityRefused)
    ));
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
fn first_acquisition_contention_without_established_control_has_no_holder() {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::ControlBoundWritten;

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
    let mut incumbent = crash_child_at(
        "repository_leases::first_acquisition_contention_without_established_control_has_no_holder",
        &path,
        ControlBoundWritten,
        CHILD_ACQUIRE,
    );
    wait_phase(&mut incumbent, ControlBoundWritten);
    assert!(matches!(
        lease_backend(scope, &path).try_acquire(request(&path)),
        Err(LeaseError::Occupied)
    ));
    kill_reap(&mut incumbent);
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

#[cfg(feature = "lease-test-support")]
#[test]
fn self_exec_crash_barriers_refuse_regular_file_and_directory_swaps() {
    use workspace_runtime::repository_leases::RepositoryLeaseTestPhase::{
        ControlCreated, LockCreated,
    };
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

    let (root, scope, path) = setup();
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    let lock = common.join("gitvane-lease.lock");
    let moved_lock = root.path().join("moved-lock");
    let foreign = b"foreign lock bytes";
    let mut child = crash_child_at(
        "repository_leases::self_exec_crash_barriers_refuse_regular_file_and_directory_swaps",
        &path,
        LockCreated,
        CHILD_ACQUIRE,
    );
    wait_phase(&mut child, LockCreated);
    std::fs::rename(&lock, &moved_lock).unwrap();
    std::fs::write(&lock, foreign).unwrap();
    kill_reap(&mut child);
    assert_typed_refusal(retry_after_crash(scope, &path).unwrap_err());
    assert_eq!(std::fs::read(&lock).unwrap(), foreign);

    let (_root, scope, path) = setup();
    let common = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    let control = common.join("gitvane-lease-control");
    let mut child = crash_child_at(
        "repository_leases::self_exec_crash_barriers_refuse_regular_file_and_directory_swaps",
        &path,
        ControlCreated,
        CHILD_ACQUIRE,
    );
    wait_phase(&mut child, ControlCreated);
    std::fs::remove_file(&control).unwrap();
    std::fs::create_dir(&control).unwrap();
    kill_reap(&mut child);
    assert_typed_refusal(retry_after_crash(scope, &path).unwrap_err());
    assert!(control.is_dir());
}

#[cfg(feature = "lease-test-support")]
struct PhaseCounter(std::sync::atomic::AtomicUsize);

#[cfg(feature = "lease-test-support")]
impl workspace_runtime::repository_leases::RepositoryLeaseTestHook for PhaseCounter {
    fn reached(&self, _phase: workspace_runtime::repository_leases::RepositoryLeaseTestPhase) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(feature = "lease-test-support")]
#[test]
fn feature_phase_hook_has_nonzero_initialization_population() {
    let (_root, scope, path) = setup();
    let counter = Arc::new(PhaseCounter(std::sync::atomic::AtomicUsize::new(0)));
    let admission = Arc::new(scope.admit(&path).unwrap());
    let backend =
        RepositoryLocalLeaseBackend::new(scope, admission).unwrap().with_test_hook(counter.clone());
    backend.try_acquire(request(&path)).unwrap().release().unwrap();
    assert!(counter.0.load(std::sync::atomic::Ordering::SeqCst) >= 5);
}
