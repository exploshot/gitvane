#![cfg(unix)]

use agents::{
    LeaseError, LeaseId, LeaseService, RepositoryLeaseAcquire, RepositoryLeaseBackend,
    RepositoryLeaseHolder, RepositoryLeasePermit, SystemLeaseClock,
};
use sha2::{Digest, Sha256};
use std::io::{BufRead, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_leases::{
    BACKUP_RETENTION, RepositoryLeaseDiagnosis, RepositoryLocalLeaseBackend,
};
#[cfg(feature = "lease-test-support")]
use workspace_runtime::repository_leases::{RepositoryLeaseTestHook, RepositoryLeaseTestPhase};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const CONTROL: &str = "gitvane-lease-control";
const LOCK: &str = "gitvane-lease.lock";
const CHILD_PATH: &str = "NGG1966_CHILD_PATH";
const HEADER_BYTES: usize = 512;
const FRAME_BYTES: usize = 8192;
const CHECKSUM_BYTES: usize = 32;
const LENGTH_BYTES: usize = size_of::<u32>();

fn repository() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    std::fs::write(path.join("fixture"), "fixture\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("fixture")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    (root, path.canonicalize().unwrap())
}

fn backend(path: &Path) -> RepositoryLocalLeaseBackend {
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(path).unwrap(),
            path,
            GrantSource::UserDialog,
        )
        .unwrap();
    RepositoryLocalLeaseBackend::new(scope.clone(), Arc::new(scope.admit(path).unwrap())).unwrap()
}

fn request(path: &Path) -> RepositoryLeaseAcquire {
    let holder = RepositoryLeaseHolder::new(
        LeaseId::from_hex(LEASE_ID).unwrap(),
        "agent".to_owned(),
        "task".to_owned(),
    )
    .unwrap();
    RepositoryLeaseAcquire::new(path.join(".git"), path.to_path_buf(), holder).unwrap()
}

fn copy_directory(source: &Path, destination: &Path) {
    std::fs::create_dir(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_directory(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn backups(path: &Path) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for entry in std::fs::read_dir(path.join(".git")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_string_lossy().starts_with("gitvane-lease-control.backup-") {
            result.push(entry.path());
        }
    }
    result
}

fn lock_backups(path: &Path) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for entry in std::fs::read_dir(path.join(".git")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_string_lossy().starts_with("gitvane-lease.lock.backup-") {
            result.push(entry.path());
        }
    }
    result
}

fn corrupt_frame_checksums(control: &Path) {
    let mut bytes = std::fs::read(control).unwrap();
    let mut corrupted = 0;
    for offset in [HEADER_BYTES, HEADER_BYTES + FRAME_BYTES] {
        if offset + 4 > bytes.len() {
            continue;
        }
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        if length == 0 {
            continue;
        }
        assert!(length + CHECKSUM_BYTES + 4 <= FRAME_BYTES);
        bytes[offset + 4 + length] ^= 1;
        corrupted += 1;
    }
    assert!(corrupted >= 1);
    std::fs::write(control, bytes).unwrap();
}

fn change_header_lock_identity(control: &Path) {
    let mut bytes = std::fs::read(control).unwrap();
    let length = u32::from_be_bytes(bytes[..LENGTH_BYTES].try_into().unwrap()) as usize;
    assert!(length + LENGTH_BYTES + CHECKSUM_BYTES <= HEADER_BYTES);
    let mut header: serde_json::Value =
        serde_json::from_slice(&bytes[LENGTH_BYTES..LENGTH_BYTES + length]).unwrap();
    let old = header["lock"]["ino"].as_u64().unwrap();
    header["lock"]["ino"] = serde_json::Value::from(old.checked_add(1).unwrap());
    let payload = serde_json::to_vec(&header).unwrap();
    assert!(payload.len() + LENGTH_BYTES + CHECKSUM_BYTES <= HEADER_BYTES);
    bytes[..HEADER_BYTES].fill(0);
    bytes[..LENGTH_BYTES].copy_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    bytes[LENGTH_BYTES..LENGTH_BYTES + payload.len()].copy_from_slice(&payload);
    bytes[LENGTH_BYTES + payload.len()..LENGTH_BYTES + payload.len() + CHECKSUM_BYTES]
        .copy_from_slice(&Sha256::digest(&payload));
    std::fs::write(control, bytes).unwrap();
}

#[cfg(feature = "lease-test-support")]
struct StopAt(RepositoryLeaseTestPhase);

#[cfg(feature = "lease-test-support")]
impl RepositoryLeaseTestHook for StopAt {
    fn reached(&self, phase: RepositoryLeaseTestPhase) {
        if phase == self.0 {
            panic!("lease stage captured");
        }
    }
}

#[test]
fn inconsistent_valid_header_is_malformed_and_not_rebuilt() {
    let (_root, path) = repository();
    let backend = backend(&path);
    backend.try_acquire(request(&path)).unwrap().release().unwrap();
    let control = path.join(".git").join(CONTROL);
    change_header_lock_identity(&control);
    let original = std::fs::read(&control).unwrap();

    assert_eq!(backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Malformed);
    assert!(matches!(
        backend.try_acquire(request(&path)),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    assert_eq!(std::fs::read(&control).unwrap(), original);
    assert!(backups(&path).is_empty());
}

#[test]
fn inconsistent_valid_broken_header_is_malformed_and_not_rebuilt() {
    let (_root, path) = repository();
    let backend = backend(&path);
    let holder = backend.try_acquire(request(&path)).unwrap();
    backend.break_lease(holder.grant()).unwrap();
    drop(holder);
    assert_eq!(
        backend.current_record().unwrap().unwrap().status(),
        agents::RepositoryLeaseStatus::Broken
    );
    let control = path.join(".git").join(CONTROL);
    change_header_lock_identity(&control);
    let original = std::fs::read(&control).unwrap();

    assert_eq!(backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Malformed);
    assert!(matches!(
        backend.try_acquire(request(&path)),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    assert_eq!(std::fs::read(&control).unwrap(), original);
    assert!(backups(&path).is_empty());
    let repaired = backend.repair(false).unwrap();
    assert_eq!(repaired.diagnosis, RepositoryLeaseDiagnosis::Malformed);
    assert_eq!(std::fs::read(repaired.backup.unwrap()).unwrap(), original);
    backend.try_acquire(request(&path)).unwrap().release().unwrap();
}

#[cfg(feature = "lease-test-support")]
#[test]
fn hardlinked_early_stage_copies_never_change_source_files() {
    use RepositoryLeaseTestPhase::{ControlBoundWritten, NoControlWritten};

    let mut observed = 0;
    for phase in [NoControlWritten, ControlBoundWritten] {
        let (_source_root, source) = repository();
        let stopped = backend(&source).with_test_hook(Arc::new(StopAt(phase)));
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = stopped.try_acquire(request(&source));
            }))
            .is_err()
        );
        let copy_root = tempfile::tempdir().unwrap();
        let copy = copy_root.path().join("copy");
        copy_directory(&source, &copy);
        let names: &[&str] = if phase == NoControlWritten { &[LOCK] } else { &[LOCK, CONTROL] };
        for name in names {
            let source_file = source.join(".git").join(name);
            let copied_file = copy.join(".git").join(name);
            std::fs::remove_file(&copied_file).unwrap();
            std::fs::hard_link(&source_file, &copied_file).unwrap();
            assert_eq!(std::fs::metadata(&source_file).unwrap().nlink(), 2);
        }
        let source_lock = std::fs::read(source.join(".git").join(LOCK)).unwrap();
        let source_control = if phase == ControlBoundWritten {
            Some(std::fs::read(source.join(".git").join(CONTROL)).unwrap())
        } else {
            None
        };
        let copied_backend = backend(&copy);
        assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Malformed);
        assert!(matches!(
            copied_backend.try_acquire(request(&copy)),
            Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
        ));
        assert_eq!(std::fs::read(source.join(".git").join(LOCK)).unwrap(), source_lock);
        if let Some(source_control) = source_control {
            assert_eq!(std::fs::read(source.join(".git").join(CONTROL)).unwrap(), source_control);
        }
        assert!(backups(&copy).is_empty());
        observed += 1;
    }
    assert_eq!(observed, 2);
}

#[test]
fn copied_repository_with_live_record_recovers_and_keeps_backup() {
    let (_source_root, source) = repository();
    let source_backend = backend(&source);
    let holder = source_backend.try_acquire(request(&source)).unwrap();
    let copy_root = tempfile::tempdir().unwrap();
    let copy = copy_root.path().join("copy");
    copy_directory(&source, &copy);
    let old_control = std::fs::read(copy.join(".git").join(CONTROL)).unwrap();
    holder.release().unwrap();

    let copied_backend = backend(&copy);
    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Foreign);
    assert!(matches!(
        copied_backend.current_record(),
        Err(LeaseError::RepositoryLeaseForeignControlRecord)
    ));
    let new_holder = copied_backend.try_acquire(request(&copy)).unwrap();
    assert_eq!(new_holder.grant().record().worktree_path(), copy.as_path());
    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
    let backups = backups(&copy);
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read(&backups[0]).unwrap(), old_control);
    new_holder.release().unwrap();
}

#[test]
fn copied_lock_without_control_repairs_and_preserves_lock() {
    let (_source_root, source) = repository();
    let source_backend = backend(&source);
    source_backend.try_acquire(request(&source)).unwrap().release().unwrap();
    let (_copy_root, copy) = repository();
    let source_lock = source.join(".git").join(LOCK);
    let copied_lock = copy.join(".git").join(LOCK);
    std::fs::copy(&source_lock, &copied_lock).unwrap();
    assert_ne!(
        std::fs::metadata(&source_lock).unwrap().ino(),
        std::fs::metadata(&copied_lock).unwrap().ino()
    );
    let original = std::fs::read(&copied_lock).unwrap();
    let copied_backend = backend(&copy);

    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Foreign);
    copied_backend.try_acquire(request(&copy)).unwrap().release().unwrap();
    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
    let saved = lock_backups(&copy);
    assert_eq!(saved.len(), 1);
    assert_eq!(std::fs::read(&saved[0]).unwrap(), original);
    assert!(backups(&copy).is_empty());
}

#[test]
fn malformed_lock_without_control_repairs_and_preserves_original_bytes() {
    let (_root, path) = repository();
    let lock = path.join(".git").join(LOCK);
    let original = b"malformed lock";
    std::fs::write(&lock, original).unwrap();
    let backend = backend(&path);

    assert_eq!(backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Malformed);
    let repaired = backend.repair(false).unwrap();
    assert_eq!(repaired.diagnosis, RepositoryLeaseDiagnosis::Malformed);
    assert!(repaired.repaired);
    let saved = lock_backups(&path);
    assert_eq!(saved.len(), 1);
    assert_eq!(std::fs::read(&saved[0]).unwrap(), original);
    assert_eq!(repaired.backup, Some(saved[0].clone()));
    assert_eq!(backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
}

#[test]
fn copied_lock_and_control_repair_while_source_holder_is_live() {
    let (_source_root, source) = repository();
    let source_backend = backend(&source);
    let source_holder = source_backend.try_acquire(request(&source)).unwrap();
    let copy_root = tempfile::tempdir().unwrap();
    let copy = copy_root.path().join("copy");
    copy_directory(&source, &copy);
    let source_lock = source.join(".git").join(LOCK);
    let source_control = source.join(".git").join(CONTROL);
    let copied_lock = copy.join(".git").join(LOCK);
    let original_lock = std::fs::read(&source_lock).unwrap();
    let original_control = std::fs::read(&source_control).unwrap();
    assert_ne!(
        std::fs::metadata(&source_lock).unwrap().ino(),
        std::fs::metadata(&copied_lock).unwrap().ino()
    );
    assert_eq!(std::fs::metadata(&source_lock).unwrap().nlink(), 1);
    assert_eq!(std::fs::metadata(&source_control).unwrap().nlink(), 1);
    let copied_backend = backend(&copy);

    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Foreign);
    let copied_holder = copied_backend.try_acquire(request(&copy)).unwrap();
    assert_eq!(copied_holder.grant().record().worktree_path(), copy.as_path());
    assert_eq!(std::fs::read(&source_lock).unwrap(), original_lock);
    assert_eq!(std::fs::read(&source_control).unwrap(), original_control);
    assert_eq!(source_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
    assert_eq!(
        source_backend.current_record().unwrap().unwrap().status(),
        agents::RepositoryLeaseStatus::Active
    );
    let saved_lock = lock_backups(&copy);
    let saved_control = backups(&copy);
    assert_eq!(saved_lock.len(), 1);
    assert_eq!(saved_control.len(), 1);
    assert_eq!(std::fs::read(&saved_lock[0]).unwrap(), original_lock);
    assert_eq!(std::fs::read(&saved_control[0]).unwrap(), original_control);
    copied_holder.release().unwrap();
    source_holder.release().unwrap();
}

#[test]
fn copied_checkout_record_repairs_before_run_lease_acquisition() {
    let (_source_root, source) = repository();
    let source_backend = backend(&source);
    source_backend.try_acquire(request(&source)).unwrap().release().unwrap();
    let copy_root = tempfile::tempdir().unwrap();
    let copy = copy_root.path().join("copy");
    copy_directory(&source, &copy);

    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&copy).unwrap(),
            &copy,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&copy).unwrap());
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(Arc::clone(&scope), leases);
    let run_path = admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(LEASE_ID);
    let run = gate.acquire_run_lease(admission, "agent", "task", &run_path).unwrap();

    assert_eq!(run.grant().record().worktree_path(), run_path.as_path());
    assert_eq!(backups(&copy).len(), 1);
    run.release().unwrap();
}

#[test]
fn hardlinked_repository_copy_recovers_without_changing_source() {
    let (_source_root, source) = repository();
    let source_backend = backend(&source);
    let holder = source_backend.try_acquire(request(&source)).unwrap();
    let copy_root = tempfile::tempdir().unwrap();
    let copy = copy_root.path().join("copy");
    copy_directory(&source, &copy);
    for name in [LOCK, CONTROL] {
        let source_file = source.join(".git").join(name);
        let copied_file = copy.join(".git").join(name);
        std::fs::remove_file(&copied_file).unwrap();
        std::fs::hard_link(&source_file, &copied_file).unwrap();
        assert!(std::fs::metadata(&source_file).unwrap().nlink() > 1);
    }
    let copied_backend = backend(&copy);
    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Foreign);
    assert!(matches!(copied_backend.repair(false), Err(LeaseError::Occupied)));
    holder.release().unwrap();
    let source_lock = std::fs::read(source.join(".git").join(LOCK)).unwrap();
    let source_control = std::fs::read(source.join(".git").join(CONTROL)).unwrap();

    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Foreign);
    let copied_holder = copied_backend.try_acquire(request(&copy)).unwrap();
    copied_holder.release().unwrap();

    assert_eq!(std::fs::read(source.join(".git").join(LOCK)).unwrap(), source_lock);
    assert_eq!(std::fs::read(source.join(".git").join(CONTROL)).unwrap(), source_control);
    assert_eq!(source_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
    let backups = backups(&copy);
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read(&backups[0]).unwrap(), source_control);
    assert_eq!(std::fs::metadata(&backups[0]).unwrap().nlink(), 1);
    source_backend.try_acquire(request(&source)).unwrap().release().unwrap();
}

#[test]
fn control_only_hardlink_recovers_with_independent_backup() {
    let (_source_root, source) = repository();
    let source_backend = backend(&source);
    let holder = source_backend.try_acquire(request(&source)).unwrap();
    let copy_root = tempfile::tempdir().unwrap();
    let copy = copy_root.path().join("copy");
    copy_directory(&source, &copy);
    let source_control = source.join(".git").join(CONTROL);
    let copied_control = copy.join(".git").join(CONTROL);
    std::fs::remove_file(&copied_control).unwrap();
    std::fs::hard_link(&source_control, &copied_control).unwrap();
    let copied_backend = backend(&copy);
    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Foreign);
    assert!(matches!(copied_backend.repair(false), Err(LeaseError::Occupied)));
    holder.release().unwrap();
    let original = std::fs::read(&source_control).unwrap();

    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Foreign);
    copied_backend.try_acquire(request(&copy)).unwrap().release().unwrap();

    assert_eq!(std::fs::read(&source_control).unwrap(), original);
    assert_eq!(source_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
    let backups = backups(&copy);
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read(&backups[0]).unwrap(), original);
    assert_eq!(std::fs::metadata(&backups[0]).unwrap().nlink(), 1);
}

#[test]
fn missing_lock_and_live_hardlinked_control_leave_files_unchanged() {
    let (_source_root, source) = repository();
    let source_backend = backend(&source);
    let holder = source_backend.try_acquire(request(&source)).unwrap();
    let copy_root = tempfile::tempdir().unwrap();
    let copy = copy_root.path().join("copy");
    copy_directory(&source, &copy);
    let source_lock = source.join(".git").join(LOCK);
    let source_control = source.join(".git").join(CONTROL);
    let copied_lock = copy.join(".git").join(LOCK);
    let copied_control = copy.join(".git").join(CONTROL);
    std::fs::remove_file(&copied_lock).unwrap();
    std::fs::remove_file(&copied_control).unwrap();
    std::fs::hard_link(&source_control, &copied_control).unwrap();
    let original_lock = std::fs::read(&source_lock).unwrap();
    let original_control = std::fs::read(&source_control).unwrap();
    let copied_backend = backend(&copy);

    assert_eq!(copied_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Malformed);
    assert!(matches!(copied_backend.repair(false), Err(LeaseError::Occupied)));
    assert!(!copied_lock.exists());
    assert_eq!(std::fs::read(&source_lock).unwrap(), original_lock);
    assert_eq!(std::fs::read(&source_control).unwrap(), original_control);
    assert_eq!(std::fs::read(&copied_control).unwrap(), original_control);
    assert!(lock_backups(&copy).is_empty());
    assert!(backups(&copy).is_empty());
    holder.release().unwrap();
}

#[test]
fn invalid_checksum_requires_explicit_repair() {
    let (_root, path) = repository();
    let backend = backend(&path);
    backend.try_acquire(request(&path)).unwrap().release().unwrap();
    let control = path.join(".git").join(CONTROL);
    corrupt_frame_checksums(&control);
    let old_control = std::fs::read(&control).unwrap();

    assert_eq!(backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Malformed);
    assert!(matches!(
        backend.try_acquire(request(&path)),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    let preview = backend.repair(true).unwrap();
    assert_eq!(preview.diagnosis, RepositoryLeaseDiagnosis::Malformed);
    assert!(!preview.repaired);
    assert_eq!(std::fs::read(&control).unwrap(), old_control);
    assert!(backups(&path).is_empty());

    let repaired = backend.repair(false).unwrap();
    assert_eq!(repaired.diagnosis, RepositoryLeaseDiagnosis::Malformed);
    assert!(repaired.repaired);
    assert_eq!(std::fs::read(repaired.backup.unwrap()).unwrap(), old_control);
    backend.try_acquire(request(&path)).unwrap().release().unwrap();
}

#[test]
fn truncated_record_requires_explicit_repair() {
    let (_root, path) = repository();
    let backend = backend(&path);
    backend.try_acquire(request(&path)).unwrap().release().unwrap();
    let control = path.join(".git").join(CONTROL);
    let truncated = b"bad";
    std::fs::write(&control, truncated).unwrap();

    assert_eq!(backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Malformed);
    assert!(matches!(
        backend.try_acquire(request(&path)),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. })
    ));
    assert_eq!(backend.repair(true).unwrap().diagnosis, RepositoryLeaseDiagnosis::Malformed);
    assert_eq!(std::fs::read(&control).unwrap().as_slice(), truncated);
    let repaired = backend.repair(false).unwrap();
    assert!(repaired.repaired);
    assert_eq!(std::fs::read(repaired.backup.unwrap()).unwrap().as_slice(), truncated);
    backend.try_acquire(request(&path)).unwrap().release().unwrap();
}

#[test]
fn repair_refuses_live_holder() {
    if let Some(path) = std::env::var_os(CHILD_PATH) {
        let path = Path::new(&path);
        let holder = backend(path).try_acquire(request(path)).unwrap();
        println!("ready");
        std::io::stdout().flush().unwrap();
        let mut input = [0];
        std::io::stdin().read_exact(&mut input).unwrap();
        holder.release().unwrap();
        return;
    }
    let (_root, path) = repository();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["lease_repair::repair_refuses_live_holder", "--exact", "--nocapture"])
        .env(CHILD_PATH, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
    for _ in 0..4 {
        line.clear();
        assert!(output.read_line(&mut line).unwrap() > 0);
        if line.trim() == "ready" {
            break;
        }
    }
    assert_eq!(line.trim(), "ready");

    let control = path.join(".git").join(CONTROL);
    corrupt_frame_checksums(&control);
    let old_control = std::fs::read(&control).unwrap();
    let backend = backend(&path);
    assert_eq!(backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Malformed);
    assert!(matches!(backend.repair(false), Err(LeaseError::Occupied)));
    assert_eq!(std::fs::read(&control).unwrap(), old_control);
    assert!(backups(&path).is_empty());
    child.kill().unwrap();
    child.wait().unwrap();
}

fn plant_foreign_record(main: &Path) -> Vec<u8> {
    let (_root, source) = repository();
    backend(&source).try_acquire(request(&source)).unwrap().release().unwrap();
    let control = std::fs::read(source.join(".git").join(CONTROL)).unwrap();
    std::fs::copy(source.join(".git").join(LOCK), main.join(".git").join(LOCK)).unwrap();
    std::fs::write(main.join(".git").join(CONTROL), &control).unwrap();
    control
}

#[test]
fn record_of_removed_linked_worktree_is_healthy_for_the_main_checkout() {
    let (_root, main) = repository();
    let worktrees = tempfile::tempdir().unwrap();
    let linked = worktrees.path().join("lane");
    let repo = git2::Repository::open(&main).unwrap();
    repo.worktree("lane", &linked, None).unwrap();
    let linked = linked.canonicalize().unwrap();
    let holder = backend(&linked)
        .try_acquire(
            RepositoryLeaseAcquire::new(
                main.join(".git"),
                linked.clone(),
                RepositoryLeaseHolder::new(
                    LeaseId::from_hex(LEASE_ID).unwrap(),
                    "agent".to_owned(),
                    "task".to_owned(),
                )
                .unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
    holder.release().unwrap();
    let main_backend = backend(&main);
    assert_eq!(main_backend.current_record().unwrap().unwrap().worktree_path(), linked.as_path());
    std::fs::remove_dir_all(&linked).unwrap();
    std::fs::remove_dir_all(main.join(".git").join("worktrees").join("lane")).unwrap();

    assert_eq!(main_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Healthy);
    assert!(main.join(".git").join(CONTROL).is_file());
    main_backend.try_acquire(request(&main)).unwrap().release().unwrap();
    assert!(backups(&main).is_empty());
    assert!(lock_backups(&main).is_empty());

    let mut newest = Vec::new();
    for _ in 0..BACKUP_RETENTION + 2 {
        newest = plant_foreign_record(&main);
        assert_eq!(main_backend.diagnose().unwrap(), RepositoryLeaseDiagnosis::Foreign);
        main_backend.try_acquire(request(&main)).unwrap().release().unwrap();
    }
    assert_eq!(backups(&main).len(), BACKUP_RETENTION);
    assert_eq!(lock_backups(&main).len(), BACKUP_RETENTION);
    assert!(backups(&main).iter().any(|path| std::fs::read(path).unwrap() == newest));
}
