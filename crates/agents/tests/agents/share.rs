use agents::RepositoryLeaseFence;
use agents::microvm::share::{MAX_ANCHORED_FILE_BYTES, WorktreeShare};
use git_engine::AgentWorktreeIdentity;
use git2::{Repository, Signature};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::{AgentRunId, WorktreeId};
use std::ffi::OsStr;
use std::fs::{self, File, FileTimes};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

use super::live_guest;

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

#[test]
#[ignore]
fn live_guest_share_preserves_bytes_mode_and_mtime_and_refuses_escape_after_removal() {
    let fixture = Fixture::new();
    live_guest::install_fixture(&fixture.identity.canonical_path);
    let share = fixture.share();
    let root = live_guest::external_scratch_root();
    let guest = live_guest::LiveGuest::start(
        &fixture.identity.canonical_path,
        &root,
        "11111111111111111111111111111111",
    );
    guest.command("write-share");
    let cases: [(&str, &[u8]); 3] = [
        ("binary.dat", b"\x00\xff\x80\x01"),
        ("crlf.txt", b"first\r\nsecond\r\n"),
        ("no-final-newline.txt", b"last"),
    ];
    let mut tested = 0;
    for (name, expected) in cases {
        tested += 1;
        let path = fixture.identity.canonical_path.join(name);
        assert_eq!(fs::read(&path).expect("host bytes"), expected);
        assert_eq!(share.reader().read(Path::new(name)).expect("anchored bytes").bytes, expected);
    }
    assert!(tested > 0);
    let executable = fixture.identity.canonical_path.join("executable.sh");
    let metadata = fs::metadata(&executable).expect("host executable");
    assert_eq!(metadata.permissions().mode() & 0o777, EXECUTABLE_MODE);
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    assert_eq!(metadata.modified().expect("host mtime"), modified);
    let anchored = share.reader().read(Path::new("executable.sh")).expect("anchored executable");
    assert_eq!(anchored.mode & 0o777, EXECUTABLE_MODE);
    assert_eq!(anchored.modified, modified);
    guest.command("escape");
    assert_unsafe(share.reader().read(Path::new("escape")), MicroVmStage::Mount);
    assert_unsafe(share.reader().read(Path::new("../checkout/README.md")), MicroVmStage::Mount);
    let moved = fixture.identity.canonical_path.with_extension("removed");
    fs::rename(&fixture.identity.canonical_path, &moved).expect("detach live worktree");
    fs::remove_dir_all(&moved).expect("remove live worktree");
    assert_unsafe(share.revalidate(), MicroVmStage::Mount);
    let scratch = guest.stop();
    assert!(!scratch.exists());
}

#[test]
#[ignore]
fn live_guest_share_transfer_times_real_repository_fixture() {
    let source = PathBuf::from(
        std::env::var("NGG_MICROVM_REAL_REPOSITORY").expect("real repository fixture"),
    );
    assert!(source.join(".git").exists());
    let fixture = Fixture::new();
    live_guest::install_fixture(&fixture.identity.canonical_path);
    let destination = fixture.identity.canonical_path.join("real-repository-fixture");
    let (files, bytes) = copy_repository_files(&source, &destination);
    assert!(files > 0);
    assert!(bytes > 0);
    let root = live_guest::external_scratch_root();
    let guest = live_guest::LiveGuest::start(
        &fixture.identity.canonical_path,
        &root,
        "22222222222222222222222222222222",
    );
    let output = guest.command("transfer");
    let report = String::from_utf8(output).expect("throughput report");
    assert!(report.contains(&format!("files={files} bytes={bytes} elapsed_ns=")));
    println!("repository={} {report}", source.display());
    let scratch = guest.stop();
    assert!(!scratch.exists());
}

fn copy_repository_files(source: &Path, destination: &Path) -> (usize, u64) {
    let repository = Repository::open(source).expect("real repository");
    let index = repository.index().expect("real repository index");
    assert!(index.len() > 0);
    let mut files = 0;
    let mut bytes = 0;
    for entry in index.iter() {
        let relative = Path::new(OsStr::from_bytes(&entry.path));
        let path = source.join(relative);
        let metadata = fs::symlink_metadata(&path).expect("tracked file metadata");
        if metadata.is_file() {
            let output = destination.join(relative);
            fs::create_dir_all(output.parent().expect("tracked file parent"))
                .expect("fixture directory");
            fs::copy(path, output).expect("fixture file");
            files += 1;
            bytes += metadata.len();
        }
    }
    (files, bytes)
}
