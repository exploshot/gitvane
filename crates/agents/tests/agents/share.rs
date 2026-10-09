use agents::RepositoryLeaseFence;
use agents::microvm::share::{MAX_ANCHORED_FILE_BYTES, WorktreeShare};
use git_engine::AgentWorktreeIdentity;
use git2::{Index, Repository, Signature};
use rustix::fs::{Mode, OFlags, mkdirat, open, openat, renameat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::{AgentRunId, WorktreeId};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, FileTimes};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

use super::live_guest;

const RUN_BYTES: [u8; 16] = [11; 16];
const WORKTREE_BYTES: [u8; 16] = [22; 16];
const FENCE: u64 = 1;
const INITIAL_FILE: &str = "README.md";
const INITIAL_FILE_BYTES: &[u8] = b"initial\n";
const UNTRACKED_FILE: &str = "untracked-payload";
const UNTRACKED_FILE_BYTES: &[u8] = b"original untracked bytes";
const REPLACEMENT_FILE_BYTES: &[u8] = b"replacement tracked bytes";
const GIT_DIRECTORY: &str = ".git";
const GIT_INDEX: &str = "index";
const GIT_DIRECTORY_POINTER_PREFIX: &str = "gitdir: ";
const MAX_GIT_DIRECTORY_POINTER_BYTES: u64 = 4096;
const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const INITIAL_COMMIT: &str = "initial";
const EXECUTABLE_MODE: u32 = 0o755;
const FILE_BYTES: &[u8] = b"\xff\x80\r\nlast";
const MOUNT_DIRECTORY: &str = "mounted-directory";
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const OUTPUT_FILE_FLAGS: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const OUTPUT_DIRECTORY_MODE: Mode =
    Mode::RWXU.union(Mode::RGRP).union(Mode::XGRP).union(Mode::ROTH).union(Mode::XOTH);
const OUTPUT_FILE_MODE: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::RGRP).union(Mode::ROTH);
const COPY_BUFFER_BYTES: usize = 1024 * 1024;
const TRANSFER_REPORT_PREFIX: &str = "NGG_MICROVM_TRANSFER";
const GIT_MODE_TYPE_MASK: u32 = 0o170000;
const GIT_REGULAR_FILE_TYPE: u32 = 0o100000;

struct TransferManifest {
    files: BTreeMap<PathBuf, FileEvidence>,
    bytes: u64,
}

struct FileEvidence {
    bytes: u64,
    digest: [u8; 32],
}

struct DestinationDirectory {
    parent: File,
    name: OsString,
    directory: File,
}

impl DestinationDirectory {
    fn current(&self) -> io::Result<File> {
        let current = File::from(openat(
            &self.parent,
            self.name.as_os_str(),
            DIRECTORY_FLAGS,
            Mode::empty(),
        )?);
        let expected = self.directory.metadata()?;
        let actual = current.metadata()?;
        if (actual.dev(), actual.ino()) != (expected.dev(), expected.ino()) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "fixture directory moved"));
        }
        Ok(current)
    }
}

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
        fs::write(checkout.join(INITIAL_FILE), INITIAL_FILE_BYTES).expect("initial file");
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
    let manifest = copy_repository_files(&source, &destination);
    let files = manifest.files.len();
    let bytes = manifest.bytes;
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
    let expected = format!("files={files} bytes={bytes} elapsed_ns=");
    let elapsed_ns = report
        .trim()
        .strip_prefix(&expected)
        .expect("matching throughput report")
        .parse::<u64>()
        .expect("elapsed nanoseconds");
    assert!(elapsed_ns > 0);
    verify_transfer_output(&fixture.identity.canonical_path.join("transfer-output"), &manifest)
        .expect("guest output matches repository fixture");
    println!("\n{TRANSFER_REPORT_PREFIX} files={files} bytes={bytes} elapsed_ns={elapsed_ns}");
    let scratch = guest.stop();
    assert!(!scratch.exists());
}

#[test]
fn repository_fixture_rejects_symlinked_index_parent() {
    let fixture = Fixture::new();
    let nested = fixture.checkout.join("nested");
    fs::create_dir(&nested).expect("tracked directory");
    fs::write(nested.join("payload"), b"tracked").expect("tracked bytes");
    let repository = Repository::open(&fixture.checkout).expect("repository");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("nested/payload")).expect("stage tracked file");
    index.write().expect("write index");
    let outside = fixture.checkout.parent().expect("fixture root").join("outside");
    fs::create_dir(&outside).expect("outside directory");
    let secret = b"outside secret";
    fs::write(outside.join("payload"), secret).expect("outside file");
    fs::rename(&nested, fixture.checkout.join("saved-nested")).expect("move tracked directory");
    symlink(&outside, &nested).expect("replace tracked directory");
    let destination = fixture.identity.canonical_path.join("fixture-copy");
    let result =
        std::panic::catch_unwind(|| copy_repository_files(&fixture.checkout, &destination));
    assert!(result.is_err());
    assert_ne!(fs::read(destination.join("nested/payload")).ok(), Some(secret.to_vec()));
}

#[test]
fn repository_fixture_rejects_symlinked_index_file() {
    let fixture = Fixture::new();
    let outside = fixture.checkout.parent().expect("fixture root").join("outside-file");
    fs::write(&outside, b"outside secret").expect("outside file");
    fs::remove_file(fixture.checkout.join(INITIAL_FILE)).expect("remove tracked file");
    symlink(&outside, fixture.checkout.join(INITIAL_FILE)).expect("replace tracked file");
    let destination = fixture.identity.canonical_path.join("fixture-copy");
    let result =
        std::panic::catch_unwind(|| copy_repository_files(&fixture.checkout, &destination));
    assert!(result.is_err());
    assert!(!destination.join(INITIAL_FILE).exists());
}

#[test]
fn repository_fixture_uses_original_root_after_source_path_swap() {
    let fixture = Fixture::new();
    let moved = fixture.checkout.with_extension("moved");
    let destination = fixture.checkout.parent().expect("fixture root").join("fixture-copy");
    let outside = b"replacement repository bytes";
    let result = std::panic::catch_unwind(|| {
        copy_repository_files_with_hooks(
            &fixture.checkout,
            &destination,
            || {},
            || {
                fs::rename(&fixture.checkout, &moved).expect("move source repository");
                fs::create_dir(&fixture.checkout).expect("replace source repository");
                fs::write(fixture.checkout.join(INITIAL_FILE), outside)
                    .expect("replacement tracked file");
            },
            || {},
            || {},
        )
    });
    assert_ne!(fs::read(destination.join(INITIAL_FILE)).ok(), Some(outside.to_vec()));
    assert!(result.is_ok());
    assert_eq!(fs::read(destination.join(INITIAL_FILE)).expect("copied file"), INITIAL_FILE_BYTES);
}

#[test]
fn repository_fixture_does_not_follow_swapped_destination_root() {
    let fixture = Fixture::new();
    let destination = fixture.identity.canonical_path.join("fixture-copy");
    let moved = fixture.identity.canonical_path.join("moved-fixture-copy");
    let outside = fixture.checkout.parent().expect("fixture root").join("outside-directory");
    fs::create_dir(&outside).expect("outside directory");
    let secret = b"outside original bytes";
    fs::write(outside.join(INITIAL_FILE), secret).expect("outside file");
    let result = std::panic::catch_unwind(|| {
        copy_repository_files_with_hooks(
            &fixture.checkout,
            &destination,
            || {},
            || {},
            || {
                fs::rename(&destination, &moved).expect("move destination directory");
                symlink(&outside, &destination).expect("replace destination with symlink");
            },
            || {},
        )
    });
    assert_eq!(fs::read(outside.join(INITIAL_FILE)).expect("outside file"), secret);
    assert!(result.is_err());
    assert!(moved.is_dir());
    assert!(!moved.join(INITIAL_FILE).exists());
}

#[test]
fn repository_fixture_uses_held_index_during_transient_source_swap() {
    let fixture = Fixture::new();
    fs::write(fixture.checkout.join(UNTRACKED_FILE), UNTRACKED_FILE_BYTES)
        .expect("untracked original file");
    let moved = fixture.checkout.with_extension("moved");
    let destination = fixture.identity.canonical_path.join("fixture-copy");
    let manifest = copy_repository_files_with_hooks(
        &fixture.checkout,
        &destination,
        || {
            fs::rename(&fixture.checkout, &moved).expect("move original repository");
            let replacement = Repository::init(&fixture.checkout).expect("replacement repository");
            fs::write(fixture.checkout.join(UNTRACKED_FILE), REPLACEMENT_FILE_BYTES)
                .expect("replacement file");
            let mut index = replacement.index().expect("replacement index");
            index.add_path(Path::new(UNTRACKED_FILE)).expect("stage replacement file");
            index.write().expect("write replacement index");
        },
        || {
            fs::remove_dir_all(&fixture.checkout).expect("remove replacement repository");
            fs::rename(&moved, &fixture.checkout).expect("restore original repository");
        },
        || {},
        || {},
    );
    assert!(!manifest.files.is_empty());
    assert!(manifest.files.contains_key(Path::new(INITIAL_FILE)));
    assert!(!manifest.files.contains_key(Path::new(UNTRACKED_FILE)));
    assert_eq!(
        fs::read(destination.join(INITIAL_FILE)).expect("original file"),
        INITIAL_FILE_BYTES
    );
    assert!(!destination.join(UNTRACKED_FILE).exists());
}

#[test]
fn repository_fixture_reads_linked_worktree_index() {
    let fixture = Fixture::new();
    let destination = fixture.identity.canonical_path.join("fixture-copy");
    let manifest = copy_repository_files(&fixture.identity.canonical_path, &destination);
    assert!(!manifest.files.is_empty());
    assert!(manifest.files.contains_key(Path::new(INITIAL_FILE)));
    assert_eq!(
        fs::read(destination.join(INITIAL_FILE)).expect("linked worktree file"),
        INITIAL_FILE_BYTES
    );
}

#[test]
fn repository_fixture_refuses_destination_moved_into_active_checkout() {
    let fixture = Fixture::new();
    let destination = fixture.identity.canonical_path.join("fixture-copy");
    let moved = fixture.checkout.join("moved-fixture-copy");
    let result = std::panic::catch_unwind(|| {
        copy_repository_files_with_hooks(
            &fixture.checkout,
            &destination,
            || {},
            || {},
            || fs::rename(&destination, &moved).expect("move destination to active checkout"),
            || {},
        )
    });
    assert!(result.is_err());
    assert!(moved.is_dir());
    assert!(!moved.join(INITIAL_FILE).exists());
}

#[test]
fn repository_fixture_does_not_write_after_destination_check_moves_into_active_checkout() {
    let fixture = Fixture::new();
    let destination = fixture.identity.canonical_path.join("fixture-copy");
    let moved = fixture.checkout.join("moved-fixture-copy");
    let result = std::panic::catch_unwind(|| {
        copy_repository_files_with_hooks(
            &fixture.checkout,
            &destination,
            || {},
            || {},
            || {},
            || fs::rename(&destination, &moved).expect("move checked destination"),
        )
    });
    assert!(result.is_err());
    assert!(moved.is_dir());
    assert!(!moved.join(INITIAL_FILE).exists());
}

#[test]
fn transfer_output_verification_rejects_corruption_and_omission() {
    let fixture = Fixture::new();
    let destination = fixture.identity.canonical_path.join("fixture-copy");
    let manifest = copy_repository_files(&fixture.checkout, &destination);
    assert!(!manifest.files.is_empty());
    let output = fixture.identity.canonical_path.join("transfer-output");
    fs::create_dir(&output).expect("output directory");
    fs::copy(destination.join(INITIAL_FILE), output.join(INITIAL_FILE)).expect("guest copy");
    verify_transfer_output(&output, &manifest).expect("matching output");
    fs::write(output.join(INITIAL_FILE), b"corrupt\n").expect("corrupt output");
    assert!(verify_transfer_output(&output, &manifest).is_err());
    fs::remove_file(output.join(INITIAL_FILE)).expect("omit output");
    assert!(verify_transfer_output(&output, &manifest).is_err());
    symlink(destination.join(INITIAL_FILE), output.join(INITIAL_FILE)).expect("link output");
    assert!(verify_transfer_output(&output, &manifest).is_err());
}

fn copy_repository_files(source: &Path, destination: &Path) -> TransferManifest {
    copy_repository_files_with_hooks(source, destination, || {}, || {}, || {}, || {})
}

fn copy_repository_files_with_hooks(
    source: &Path,
    destination: &Path,
    before_index: impl FnOnce(),
    after_index: impl FnOnce(),
    after_destination_open: impl FnOnce(),
    after_destination_check: impl FnOnce(),
) -> TransferManifest {
    let directory =
        File::from(open(source, DIRECTORY_FLAGS, Mode::empty()).expect("repository directory"));
    let git_directory = open_git_directory(&directory);
    before_index();
    let mut source_index = File::from(
        openat(&git_directory, GIT_INDEX, FILE_FLAGS, Mode::empty())
            .expect("repository index file"),
    );
    assert!(source_index.metadata().expect("index metadata").is_file());
    let mut snapshot = tempfile::NamedTempFile::new().expect("index snapshot");
    io::copy(&mut source_index, &mut snapshot).expect("snapshot repository index");
    let index = Index::open(snapshot.path()).expect("snapshot index");
    assert!(index.len() > 0);
    after_index();
    let output_directory = open_destination_directory(destination);
    after_destination_open();
    output_directory.current().expect("fixture directory in share");
    after_destination_check();
    let staging = tempfile::tempdir_in(destination.parent().expect("destination parent"))
        .expect("staged fixture directory");
    let staging_directory =
        File::from(open(staging.path(), DIRECTORY_FLAGS, Mode::empty()).expect("staged directory"));
    let mut files = BTreeMap::new();
    let mut bytes = 0;
    for entry in index.iter() {
        if entry.mode & GIT_MODE_TYPE_MASK != GIT_REGULAR_FILE_TYPE {
            continue;
        }
        let relative = Path::new(OsStr::from_bytes(&entry.path));
        let mut input = open_anchored_file(&directory, relative).expect("regular tracked file");
        let mut output =
            open_anchored_output_file(&staging_directory, relative).expect("fixture file");
        let evidence = copy_with_evidence(&mut input, &mut output).expect("fixture bytes");
        bytes += evidence.bytes;
        assert!(files.insert(relative.to_path_buf(), evidence).is_none());
    }
    assert!(!files.is_empty());
    output_directory.current().expect("fixture directory remains in share");
    staging_directory
        .set_permissions(fs::Permissions::from_mode(EXECUTABLE_MODE))
        .expect("staged fixture permissions");
    renameat(
        &output_directory.parent,
        staging.path().file_name().expect("staged fixture name"),
        &output_directory.parent,
        output_directory.name.as_os_str(),
    )
    .expect("publish fixture directory");
    let _ = staging.keep();
    TransferManifest { files, bytes }
}

fn open_git_directory(directory: &File) -> File {
    let entry = File::from(
        openat(directory, GIT_DIRECTORY, FILE_FLAGS, Mode::empty())
            .expect("repository metadata entry"),
    );
    let metadata = entry.metadata().expect("repository metadata type");
    if metadata.is_dir() {
        return entry;
    }
    assert!(metadata.is_file());
    let mut pointer = String::new();
    entry
        .take(MAX_GIT_DIRECTORY_POINTER_BYTES + 1)
        .read_to_string(&mut pointer)
        .expect("repository metadata pointer");
    assert!(pointer.len() <= MAX_GIT_DIRECTORY_POINTER_BYTES as usize);
    let target = pointer
        .trim_end()
        .strip_prefix(GIT_DIRECTORY_POINTER_PREFIX)
        .expect("linked worktree metadata pointer");
    let path = Path::new(target);
    let mut current = if path.is_absolute() {
        File::from(open(Path::new("/"), DIRECTORY_FLAGS, Mode::empty()).expect("filesystem root"))
    } else {
        directory.try_clone().expect("held worktree root")
    };
    for component in path.components() {
        current = match component {
            Component::RootDir | Component::CurDir => current,
            Component::ParentDir => File::from(
                openat(&current, "..", DIRECTORY_FLAGS, Mode::empty())
                    .expect("linked metadata parent"),
            ),
            Component::Normal(name) => File::from(
                openat(&current, name, DIRECTORY_FLAGS, Mode::empty())
                    .expect("linked metadata directory"),
            ),
            Component::Prefix(_) => panic!("invalid linked metadata path"),
        };
    }
    current
}

fn open_destination_directory(destination: &Path) -> DestinationDirectory {
    let parent = destination.parent().expect("destination parent");
    let name = destination.file_name().expect("destination name").to_os_string();
    let parent = File::from(open(parent, DIRECTORY_FLAGS, Mode::empty()).expect("guest share"));
    mkdirat(&parent, name.as_os_str(), OUTPUT_DIRECTORY_MODE).expect("create fixture directory");
    let directory = File::from(
        openat(&parent, name.as_os_str(), DIRECTORY_FLAGS, Mode::empty())
            .expect("fixture directory"),
    );
    DestinationDirectory { parent, name, directory }
}

fn open_anchored_output_file(directory: &File, relative: &Path) -> io::Result<File> {
    let mut components = relative.components().peekable();
    if relative.is_absolute() || components.peek().is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path"));
    }
    let mut parent = directory.try_clone()?;
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path"));
        };
        if components.peek().is_some() {
            match mkdirat(&parent, name, OUTPUT_DIRECTORY_MODE) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
            parent = File::from(openat(&parent, name, DIRECTORY_FLAGS, Mode::empty())?);
        } else {
            return openat(&parent, name, OUTPUT_FILE_FLAGS, OUTPUT_FILE_MODE)
                .map(File::from)
                .map_err(Into::into);
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path"))
}

fn open_anchored_file(directory: &File, relative: &Path) -> io::Result<File> {
    let mut components = relative.components().peekable();
    if relative.is_absolute() || components.peek().is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path"));
    }
    let mut parent = directory.try_clone()?;
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path"));
        };
        if components.peek().is_some() {
            parent = File::from(openat(&parent, name, DIRECTORY_FLAGS, Mode::empty())?);
        } else {
            let file = File::from(openat(&parent, name, FILE_FLAGS, Mode::empty())?);
            if !file.metadata()?.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "tracked file is not regular",
                ));
            }
            return Ok(file);
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path"))
}

fn copy_with_evidence(input: &mut File, output: &mut File) -> io::Result<FileEvidence> {
    let mut digest = Sha256::new();
    let mut bytes = 0;
    let mut buffer = [0; COPY_BUFFER_BYTES];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        digest.update(&buffer[..count]);
        bytes += count as u64;
    }
    Ok(FileEvidence { bytes, digest: digest.finalize().into() })
}

fn verify_transfer_output(root: &Path, manifest: &TransferManifest) -> io::Result<()> {
    if manifest.files.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty transfer manifest"));
    }
    let directory = File::from(open(root, DIRECTORY_FLAGS, Mode::empty())?);
    let mut verified = 0;
    for (relative, expected) in &manifest.files {
        let mut file = open_anchored_file(&directory, relative)?;
        let mut digest = Sha256::new();
        let mut bytes = 0;
        let mut buffer = [0; COPY_BUFFER_BYTES];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
            bytes += count as u64;
        }
        let actual_digest: [u8; 32] = digest.finalize().into();
        if bytes != expected.bytes || actual_digest != expected.digest {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "guest output differs"));
        }
        verified += 1;
    }
    assert!(verified > 0);
    Ok(())
}
