use agents::RepositoryLeaseFence;
use agents::microvm::share::{MAX_ANCHORED_FILE_BYTES, WorktreeShare};
use git_engine::AgentWorktreeIdentity;
use git2::{Repository, Signature};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::{AgentRunId, WorktreeId};
use std::fs::{self, File, FileTimes};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

const RUN_BYTES: [u8; 16] = [11; 16];
const WORKTREE_BYTES: [u8; 16] = [22; 16];
const FENCE: u64 = 1;
const INITIAL_FILE: &str = "README.md";
const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const INITIAL_COMMIT: &str = "initial";
const EXECUTABLE_MODE: u32 = 0o755;
const FILE_BYTES: &[u8] = b"\xff\x80\r\nlast";
const MOUNT_DIRECTORY: &str = "mounted-directory";
const MOUNT_NONCE_FILE: &str = ".gitvane-mount-nonce";
const MOUNT_NONCE_MODE: u32 = 0o600;
const MOUNT_NONCE_BYTES: usize = 32;
const STALE_NONCE_BYTE: u8 = 7;
const OUTSIDE_CHALLENGE_FILE: &str = "outside-challenge";

struct Fixture {
    _root: TempDir,
    checkout: PathBuf,
    identity: AgentWorktreeIdentity,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary root");
        let root_path = root.path().canonicalize().expect("canonical root");
        let checkout = root_path.join("checkout");
        let repo = Repository::init(&checkout).expect("repository");
        fs::write(checkout.join(INITIAL_FILE), b"initial\n").expect("initial file");
        let mut index = repo.index().expect("index");
        index.add_path(Path::new(INITIAL_FILE)).expect("stage");
        index.write().expect("index write");
        let tree_id = index.write_tree().expect("tree id");
        let tree = repo.find_tree(tree_id).expect("tree");
        let author = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("author");
        repo.commit(Some("HEAD"), &author, &author, INITIAL_COMMIT, &tree, &[]).expect("commit");
        let identity = git_engine::create_agent_worktree(
            checkout.to_str().expect("checkout path"),
            AgentRunId::from_bytes(RUN_BYTES),
            WorktreeId::from_bytes(WORKTREE_BYTES),
        )
        .expect("agent worktree");
        Self { _root: root, checkout, identity }
    }

    fn share(&self) -> WorktreeShare {
        WorktreeShare::prepare(&self.identity, &self.checkout, fence()).expect("worktree share")
    }
}

fn fence() -> RepositoryLeaseFence {
    RepositoryLeaseFence::new(FENCE).expect("fence")
}

fn assert_unsafe<T>(result: shared_errors::Result<T>, stage: MicroVmStage) {
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { stage: actual, reason: MicroVmRefusal::UnsafeWorktree })
            if actual == stage
    ));
}

#[test]
fn real_agent_worktree_has_one_share_and_preserves_file_properties() {
    let fixture = Fixture::new();
    let share = fixture.share();
    assert_eq!(share.fence(), fence());
    share.revalidate().expect("identity holds");
    let path = fixture.identity.canonical_path.join("nested");
    fs::create_dir(&path).expect("nested directory");
    let path = path.join("binary");
    fs::write(&path, FILE_BYTES).expect("binary file");
    fs::set_permissions(&path, fs::Permissions::from_mode(EXECUTABLE_MODE)).expect("mode");
    let timestamp = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    File::open(&path)
        .expect("file")
        .set_times(FileTimes::new().set_modified(timestamp))
        .expect("mtime");
    let host = fs::read(&path).expect("host bytes");
    let read = share.reader().read(Path::new("nested/binary")).expect("anchored read");
    assert_eq!(read.bytes, host);
    assert_eq!(read.bytes, FILE_BYTES);
    let metadata = fs::metadata(&path).expect("host metadata");
    assert_eq!(read.mode, metadata.permissions().mode());
    assert_eq!(read.mode & EXECUTABLE_MODE, EXECUTABLE_MODE);
    assert_eq!(read.modified, metadata.modified().expect("host mtime"));
    assert_eq!(read.modified, timestamp);
}

#[test]
fn mount_challenge_is_fresh_private_and_removed_after_verification_or_failure() {
    let fixture = Fixture::new();
    let challenge = fixture.identity.canonical_path.join(MOUNT_NONCE_FILE);
    let mut first = fixture.share();
    let first_bytes = fs::read(&challenge).expect("first challenge");
    assert_eq!(first_bytes.len(), MOUNT_NONCE_BYTES);
    assert_eq!(
        fs::metadata(&challenge).expect("challenge mode").permissions().mode() & 0o777,
        MOUNT_NONCE_MODE
    );
    let first_identity = first.mount_identity().expect("first mount identity");
    first.clear_mount_identity().expect("clear after verification");
    assert!(!challenge.exists());
    drop(first);
    let second = fixture.share();
    let second_bytes = fs::read(&challenge).expect("second challenge");
    assert_eq!(second_bytes.len(), MOUNT_NONCE_BYTES);
    assert_ne!(first_bytes, second_bytes);
    assert_ne!(first_identity, second.mount_identity().expect("second mount identity"));
    drop(second);
    assert!(!challenge.exists());
}

#[test]
fn stale_mount_challenge_is_replaced_before_boot() {
    let fixture = Fixture::new();
    let challenge = fixture.identity.canonical_path.join(MOUNT_NONCE_FILE);
    let stale = [STALE_NONCE_BYTE; MOUNT_NONCE_BYTES];
    fs::write(&challenge, stale).expect("stale challenge");
    fs::set_permissions(&challenge, fs::Permissions::from_mode(MOUNT_NONCE_MODE))
        .expect("stale challenge mode");
    let share = fixture.share();
    let fresh = fs::read(&challenge).expect("fresh challenge");
    assert_eq!(fresh.len(), MOUNT_NONCE_BYTES);
    assert_ne!(fresh, stale);
    share.mount_identity().expect("fresh mount identity");
    drop(share);
    assert!(!challenge.exists());
}

#[test]
fn symlinked_mount_challenge_is_refused_before_boot() {
    let fixture = Fixture::new();
    let challenge = fixture.identity.canonical_path.join(MOUNT_NONCE_FILE);
    let outside = fixture.checkout.join(OUTSIDE_CHALLENGE_FILE);
    let stale = [STALE_NONCE_BYTE; MOUNT_NONCE_BYTES];
    fs::write(&outside, stale).expect("outside challenge");
    symlink(&outside, &challenge).expect("symlinked challenge");
    assert_unsafe(
        WorktreeShare::prepare(&fixture.identity, &fixture.checkout, fence()),
        MicroVmStage::Preflight,
    );
    assert!(fs::symlink_metadata(&challenge).expect("symlink retained").file_type().is_symlink());
    assert_eq!(fs::read(&outside).expect("outside retained"), stale);
}

#[test]
fn directory_mount_challenge_is_refused_before_boot() {
    let fixture = Fixture::new();
    let challenge = fixture.identity.canonical_path.join(MOUNT_NONCE_FILE);
    fs::create_dir(&challenge).expect("directory challenge");
    assert_unsafe(
        WorktreeShare::prepare(&fixture.identity, &fixture.checkout, fence()),
        MicroVmStage::Mount,
    );
    assert!(challenge.is_dir());
}

#[test]
fn overlapping_active_checkout_is_refused() {
    let fixture = Fixture::new();
    let worktree = fixture.identity.canonical_path.clone();
    let cases = [
        worktree.clone(),
        worktree.parent().expect("worktree parent").to_path_buf(),
        worktree.join("inside"),
    ];
    fs::create_dir(worktree.join("inside")).expect("descendant");
    let mut tested = 0;
    for active in cases {
        tested += 1;
        assert_unsafe(
            WorktreeShare::prepare(&fixture.identity, &active, fence()),
            MicroVmStage::Preflight,
        );
    }
    assert!(tested > 0);
}

#[test]
fn symlinked_root_and_intermediate_component_are_refused() {
    let fixture = Fixture::new();
    let original = fixture.identity.canonical_path.clone();
    let renamed = original.with_extension("moved");
    fs::rename(&original, &renamed).expect("rename worktree");
    symlink(&renamed, &original).expect("root symlink");
    assert_unsafe(
        WorktreeShare::prepare(&fixture.identity, &fixture.checkout, fence()),
        MicroVmStage::Preflight,
    );
    fs::remove_file(&original).expect("remove symlink");
    fs::rename(&renamed, &original).expect("restore worktree");
    let parent = original.parent().expect("leased root");
    let renamed_parent = parent.with_extension("moved");
    fs::rename(parent, &renamed_parent).expect("rename parent");
    symlink(&renamed_parent, parent).expect("parent symlink");
    assert_unsafe(
        WorktreeShare::prepare(&fixture.identity, &fixture.checkout, fence()),
        MicroVmStage::Preflight,
    );
}

#[test]
fn changed_or_removed_worktree_is_refused_on_revalidation() {
    let cases = [false, true];
    let mut tested = 0;
    for remove in cases {
        tested += 1;
        let fixture = Fixture::new();
        let share = fixture.share();
        let original = &fixture.identity.canonical_path;
        let renamed = original.with_extension("moved");
        fs::rename(original, &renamed).expect("rename worktree");
        if !remove {
            fs::create_dir(original).expect("replacement inode");
        }
        assert_unsafe(share.revalidate(), MicroVmStage::Mount);
        assert_unsafe(share.reader().read(Path::new(INITIAL_FILE)), MicroVmStage::Mount);
    }
    assert!(tested > 0);
}

#[test]
fn changed_nested_directory_is_refused_after_mount() {
    let fixture = Fixture::new();
    let directory = fixture.identity.canonical_path.join(MOUNT_DIRECTORY);
    fs::create_dir(&directory).expect("nested directory");
    let share = fixture.share();
    let moved = directory.with_extension("moved");
    fs::rename(&directory, &moved).expect("move nested directory");
    fs::create_dir(&directory).expect("replacement directory");
    assert_unsafe(share.revalidate_after_mount(), MicroVmStage::Mount);
}

#[test]
fn changed_recorded_owner_and_missing_path_are_refused() {
    let fixture = Fixture::new();
    let mut identity = fixture.identity.clone();
    identity.admin_identity.push('x');
    assert_unsafe(
        WorktreeShare::prepare(&identity, &fixture.checkout, fence()),
        MicroVmStage::Preflight,
    );
    fs::rename(
        &fixture.identity.canonical_path,
        fixture.identity.canonical_path.with_extension("moved"),
    )
    .expect("remove original path");
    assert_unsafe(
        WorktreeShare::prepare(&fixture.identity, &fixture.checkout, fence()),
        MicroVmStage::Preflight,
    );
}

#[test]
fn anchored_reader_refuses_escape_paths_and_symlinks() {
    let fixture = Fixture::new();
    let share = fixture.share();
    let outside = fixture.checkout.join(INITIAL_FILE);
    symlink(&outside, fixture.identity.canonical_path.join("escape")).expect("file symlink");
    symlink(&fixture.checkout, fixture.identity.canonical_path.join("outside"))
        .expect("directory symlink");
    let cases = [
        PathBuf::from("../checkout/README.md"),
        outside,
        PathBuf::from("escape"),
        PathBuf::from("outside/README.md"),
    ];
    let mut tested = 0;
    for path in cases {
        tested += 1;
        assert_unsafe(share.reader().read(&path), MicroVmStage::Mount);
    }
    assert!(tested > 0);
}

#[test]
fn anchored_reader_refuses_oversized_guest_file() {
    let fixture = Fixture::new();
    let share = fixture.share();
    let path = fixture.identity.canonical_path.join("oversized");
    File::create(&path)
        .expect("create guest file")
        .set_len(MAX_ANCHORED_FILE_BYTES + 1)
        .expect("grow guest file");
    assert_unsafe(share.reader().read(Path::new("oversized")), MicroVmStage::Mount);
}
