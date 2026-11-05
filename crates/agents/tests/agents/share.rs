use agents::RepositoryLeaseFence;
use agents::conflict_delivery::{
    ConflictBundleFile, STAGED_CONFLICT_BUNDLE_FILE_PREFIX, describe_conflict_bundle,
    guest_stdin_bytes, stage_conflict_bundle, stage_for_launch, verify_staged_for_launch,
};
use agents::microvm::share::{MAX_ANCHORED_FILE_BYTES, WorktreeShare};
use agents::microvm::task_protocol::{
    GuestTaskProtocol, MAX_INPUT_BYTES, MIN_GUEST_OUTPUT_UPDATES, encode_cli_request,
};
use agents::{GuestCommandSpec, GuestStdinMode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use git_engine::{AgentWorktreeIdentity, MICROVM_WORKTREE_GIT_DIRECTORY};
use git2::{Index, IndexAddOption, Repository, Signature};
use rustix::fs::{Mode, OFlags, RawMode, mkdirat, open, openat, renameat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use shared_errors::{
    ConflictAgentRefusal, Error, HostFailureCause, HostFailureSource, HostFileType, HostOperation,
    HostPredicate, MicroVmRefusal, MicroVmStage,
};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::{
    AgentRunId, ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath,
    ConflictAgentStages, ConflictBlob, StackId, StackOperationId, WorktreeId,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File, FileTimes};
use std::io::{self, Cursor, Read, Write};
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
const GIT_HEAD: &str = "HEAD";
const GIT_HEAD_LOCK: &str = "HEAD.lock";
const GIT_INDEX_LOCK: &str = "index.lock";
const RECONCILE_JOURNAL: &str = "gitvane-microvm-reconcile";
const STAGE_INDEX_BASELINE: &str = "gitvane-microvm-stage-index";
const STAGE_DISCARD_MARKER: &str = "gitvane-microvm-stage-discard";
const STAGE_PENDING_DIRECTORY: &str = ".gitvane-microvm-stage-interrupted";
const STAGE_PENDING_MARKER: &str = "gitvane-stage-pending";
const RECONCILE_COMPLETE: &str = "complete";
const GIT_DIRECTORY_POINTER_PREFIX: &str = "gitdir: ";
const GUEST_GIT_DIRECTORY: &str = "/worktree/.gitvane-guest-git";
const GUEST_HIDDEN_FILE: &str = ".guest-hidden-file";
const BARE_GUEST_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = true\n";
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
const PRIVATE_DIRECTORY_MODE: Mode = Mode::RWXU;
const PRIVATE_DIRECTORY_MODE_BITS: u32 = 0o700;
const PERMISSION_BITS_MASK: u32 = 0o777;
const OUTPUT_FILE_MODE: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::RGRP).union(Mode::ROTH);
const FIXTURE_COPY_DIRECTORY: &str = "fixture-copy";
const REAL_REPOSITORY_DIRECTORY: &str = "real-repository-fixture";
const STAGING_DIRECTORY: &str = "staging";
const PUBLISHED_DIRECTORY: &str = "published";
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

struct TransferDirectory {
    path: PathBuf,
    directory: File,
}

enum TransferTarget {
    FixtureCopy,
    RealRepository,
}

impl TransferTarget {
    fn name(&self) -> &'static str {
        match self {
            Self::FixtureCopy => FIXTURE_COPY_DIRECTORY,
            Self::RealRepository => REAL_REPOSITORY_DIRECTORY,
        }
    }
}

struct TransferCopy {
    destination: TransferDirectory,
    manifest: TransferManifest,
}

impl TransferCopy {
    fn path(&self) -> PathBuf {
        self.destination.path.join(PUBLISHED_DIRECTORY)
    }
}
const MOUNT_NONCE_FILE: &str = ".gitvane-mount-nonce";
const MOUNT_NONCE_MODE: u32 = 0o600;
const MOUNT_NONCE_BYTES: usize = 32;
const STALE_NONCE_BYTE: u8 = 7;
const OUTSIDE_CHALLENGE_FILE: &str = "outside-challenge";

struct Fixture {
    _root: TempDir,
    root_path: PathBuf,
    root_directory: File,
    checkout: PathBuf,
    identity: AgentWorktreeIdentity,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary root");
        let root_directory =
            File::from(open(root.path(), DIRECTORY_FLAGS, Mode::empty()).expect("held root"));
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
        Self { _root: root, root_path, root_directory, checkout, identity }
    }

    fn share(&self) -> WorktreeShare {
        WorktreeShare::prepare(&self.identity, &self.checkout, fence()).expect("worktree share")
    }

    fn transfer_directory(
        &self,
        target: TransferTarget,
        requested_destination: Option<&Path>,
    ) -> io::Result<TransferDirectory> {
        if requested_destination.is_some() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "caller destination refused"));
        }
        let relative = self
            .identity
            .canonical_path
            .strip_prefix(&self.root_path)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let parent = open_anchored_directory(&self.root_directory, relative)?;
        mkdirat(&parent, target.name(), PRIVATE_DIRECTORY_MODE)?;
        let directory = File::from(openat(&parent, target.name(), DIRECTORY_FLAGS, Mode::empty())?);
        directory.set_permissions(fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE_BITS))?;
        Ok(TransferDirectory { path: self.identity.canonical_path.join(target.name()), directory })
    }
}

fn fence() -> RepositoryLeaseFence {
    RepositoryLeaseFence::new(FENCE).expect("fence")
}

fn assert_unsafe<T>(result: shared_errors::Result<T>, stage: MicroVmStage) {
    match result {
        Err(Error::MicroVmRefused { stage: actual, reason: MicroVmRefusal::UnsafeWorktree }) => {
            assert_eq!(actual, stage);
        }
        Err(Error::MicroVmHostRejected { cause }) => {
            assert_eq!(cause.phase, stage);
            assert!(matches!(
                cause.source,
                HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree)
                    | HostFailureSource::WorktreeChanged
                    | HostFailureSource::RepositoryNotFound
                    | HostFailureSource::Repository { .. }
                    | HostFailureSource::InvalidRequest
            ));
        }
        _ => panic!("expected unsafe worktree rejection"),
    }
}

#[test]
fn staged_agent_worktree_gitdir_resolves_within_guest_root_and_commits() {
    let fixture = Fixture::new();
    fs::write(fixture.identity.canonical_path.join("pre-staged"), b"staged before boot\n")
        .expect("pre-staged file");
    let host_before = Repository::open(&fixture.identity.canonical_path).expect("host before boot");
    let mut host_index = host_before.index().expect("host index before boot");
    host_index.add_path(Path::new("pre-staged")).expect("pre-stage file");
    host_index.write().expect("write pre-staged index");
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("conflict bundle reference");
    stage_for_launch(&mut share, &input, &stdin).expect("stage conflict bundle");
    let bundle_path = staged_path(&fixture.identity.canonical_path, &staged_reference(&stdin));
    let bundle_name = bundle_path.file_name().expect("staged bundle filename");
    assert!(
        fs::metadata(&bundle_path).expect("staged bundle metadata").len() > MAX_INPUT_BYTES as u64
    );
    let host_pointer = fs::read_to_string(fixture.identity.canonical_path.join(GIT_DIRECTORY))
        .expect("host worktree pointer");
    assert!(host_pointer.starts_with(GIT_DIRECTORY_POINTER_PREFIX));
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    assert!(staged.is_dir());
    assert!(fs::read_dir(&staged).expect("staged entries").count() > 0);
    assert_eq!(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
            .expect("guest gitdir path"),
        PathBuf::from(GUEST_GIT_DIRECTORY)
    );
    let guest_root = tempfile::tempdir().expect("guest root");
    let guest_gitdir = guest_root.path().join(MICROVM_WORKTREE_GIT_DIRECTORY);
    copy_guest_gitdir(&staged, &guest_gitdir);
    fs::copy(&bundle_path, guest_root.path().join(bundle_name)).expect("guest conflict bundle");
    fs::write(guest_root.path().join(INITIAL_FILE), INITIAL_FILE_BYTES)
        .expect("guest initial file");
    fs::write(guest_root.path().join("pre-staged"), b"staged before boot\n")
        .expect("guest staged file");
    fs::copy(
        fixture.identity.canonical_path.join(MOUNT_NONCE_FILE),
        guest_root.path().join(MOUNT_NONCE_FILE),
    )
    .expect("guest mount nonce");
    fs::write(
        guest_root.path().join(GIT_DIRECTORY),
        format!("{GIT_DIRECTORY_POINTER_PREFIX}{}\n", guest_gitdir.display()),
    )
    .expect("guest worktree pointer");
    let config = fs::read_to_string(guest_gitdir.join("config")).expect("guest config");
    assert!(config.contains("/worktree"));
    assert!(!config.contains(&fixture.root_path.to_string_lossy().to_string()));
    fs::write(
        guest_gitdir.join("config"),
        config.replace("/worktree", &guest_root.path().to_string_lossy()),
    )
    .expect("test guest mount path");
    let guest = Repository::open(guest_root.path()).expect("guest repository");
    assert_eq!(guest.path(), guest_gitdir.as_path());
    assert_eq!(guest.commondir(), guest_gitdir.as_path());
    assert_eq!(guest.index().expect("guest staged index").len(), 2);
    let initial = guest.head().expect("guest head").target().expect("guest base");
    fs::write(guest_root.path().join("guest-change"), b"committed in guest\n")
        .expect("guest change");
    fs::write(guest_root.path().join(GUEST_HIDDEN_FILE), b"unignored hidden file\n")
        .expect("guest hidden file");
    let mut index = guest.index().expect("guest index");
    index.add_all(["*"], IndexAddOption::DEFAULT, None).expect("stage all guest paths");
    assert!(index.get_path(Path::new("guest-change"), 0).is_some());
    assert!(index.get_path(Path::new(GUEST_HIDDEN_FILE), 0).is_some());
    assert!(index.get_path(Path::new(MOUNT_NONCE_FILE), 0).is_none());
    assert!(index.get_path(Path::new(bundle_name), 0).is_none());
    index.remove_path(Path::new(GUEST_HIDDEN_FILE)).expect("unstage hidden control");
    index.write().expect("write guest index");
    let tree_id = index.write_tree().expect("guest tree id");
    let tree = guest.find_tree(tree_id).expect("guest tree");
    assert!(tree.get_name(MOUNT_NONCE_FILE).is_none());
    assert!(tree.get_path(Path::new(bundle_name)).is_err());
    let parent = guest.find_commit(initial).expect("guest parent");
    let author = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("guest author");
    let committed = guest
        .commit(Some("HEAD"), &author, &author, "guest commit", &tree, &[&parent])
        .expect("guest commit");
    assert_ne!(committed, initial);
    fs::write(fixture.identity.canonical_path.join("guest-change"), b"committed in guest\n")
        .expect("merged guest change");
    fs::remove_dir_all(&staged).expect("remove pre-run staged gitdir");
    copy_guest_gitdir(&guest_gitdir, &staged);
    git_engine::reconcile_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("reconcile guest commit");
    assert!(!staged.exists());
    let host = Repository::open(&fixture.identity.canonical_path).expect("host worktree");
    assert_eq!(host.head().expect("host head").target(), Some(committed));
    assert_eq!(host.index().expect("host index").len(), 3);
    assert!(!host.path().join(STAGE_INDEX_BASELINE).exists());
    assert_eq!(
        fs::read_to_string(fixture.identity.canonical_path.join(GIT_DIRECTORY))
            .expect("host pointer retained"),
        host_pointer
    );
    share.revalidate().expect("host share remains valid");
    assert!(bundle_path.is_file());
    share.release().expect("release host share");
    assert!(!bundle_path.exists());
    assert!(!fixture.identity.canonical_path.join(MOUNT_NONCE_FILE).exists());
    let inspection = git_engine::inspect_agent_worktree(
        fixture.checkout.to_str().expect("checkout path"),
        &fixture.identity,
    )
    .expect("inspect reconciled worktree");
    assert!(!inspection.dirty);
}

fn advance_staged_guest(staged: &Path) {
    let config_path = staged.join("config");
    let original = fs::read(&config_path).expect("guest config");
    fs::write(&config_path, BARE_GUEST_CONFIG).expect("neutral guest config");
    let guest = Repository::open_bare(staged).expect("bare staged guest");
    let parent = guest.head().expect("guest head").peel_to_commit().expect("guest parent");
    let tree = parent.tree().expect("guest tree");
    let author = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("guest author");
    guest
        .commit(Some(GIT_HEAD), &author, &author, "guest commit", &tree, &[&parent])
        .expect("advance guest head");
    fs::write(config_path, original).expect("restore guest config");
}

#[test]
fn stage_refuses_a_reused_guest_with_an_advanced_head() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    advance_staged_guest(&staged);
    assert_unsafe(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path),
        MicroVmStage::Artifact,
    );
    assert!(staged.exists());
}

#[test]
fn stage_refuses_a_reused_guest_with_hooks() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let hooks = staged.join("hooks");
    fs::create_dir(&hooks).expect("guest hooks directory");
    let hook = hooks.join("pre-commit");
    fs::write(&hook, b"exit 0\n").expect("guest hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(EXECUTABLE_MODE))
        .expect("executable guest hook");
    assert_unsafe(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path),
        MicroVmStage::Artifact,
    );
    assert!(hook.exists());
}

#[test]
fn discarding_an_unstarted_share_restores_a_clean_worktree() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    assert!(staged.is_dir());
    share.discard_unstarted().expect("discard unstarted guest gitdir");
    assert!(!staged.exists());
    let host = Repository::open(&fixture.identity.canonical_path).expect("host worktree");
    assert!(!host.path().join(STAGE_INDEX_BASELINE).exists());
    assert!(!fixture.identity.canonical_path.join(MOUNT_NONCE_FILE).exists());
    let inspection = git_engine::inspect_agent_worktree(
        fixture.checkout.to_str().expect("checkout path"),
        &fixture.identity,
    )
    .expect("inspect worktree");
    assert!(!inspection.dirty);
}

#[test]
fn stage_refuses_a_reused_guest_with_a_changed_index() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let mut guest_index = Index::open(&staged.join(GIT_INDEX)).expect("guest index");
    assert!(!guest_index.is_empty());
    guest_index.clear().expect("clear guest index");
    guest_index.write().expect("write guest index");
    assert_unsafe(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path),
        MicroVmStage::Artifact,
    );
    assert!(staged.exists());
}

#[test]
fn stage_refuses_a_reused_guest_after_host_index_changes() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let host = Repository::open(&fixture.identity.canonical_path).expect("host worktree");
    fs::write(fixture.identity.canonical_path.join("new-host-file"), b"host change\n")
        .expect("host file");
    let mut host_index = host.index().expect("host index");
    host_index.add_path(Path::new("new-host-file")).expect("stage host file");
    host_index.write().expect("write host index");
    assert_unsafe(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path),
        MicroVmStage::Artifact,
    );
    assert!(staged.exists());
}

#[test]
fn reconcile_refuses_a_host_index_changed_during_guest_run() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    advance_staged_guest(&staged);
    let host = Repository::open(&fixture.identity.canonical_path).expect("host worktree");
    let before_head = fs::read(host.path().join(GIT_HEAD)).expect("host head");
    fs::write(fixture.identity.canonical_path.join("host-staged"), b"host change\n")
        .expect("host change");
    let mut index = host.index().expect("host index");
    index.add_path(Path::new("host-staged")).expect("stage host change");
    index.write().expect("write host index");
    let before_index = fs::read(host.path().join(GIT_INDEX)).expect("changed host index");
    let result = git_engine::reconcile_microvm_worktree_gitdir(&fixture.identity.canonical_path);
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Reconcile,
            reason: MicroVmRefusal::HarvestRefused
        })
    ));
    assert_eq!(fs::read(host.path().join(GIT_HEAD)).expect("host head after refusal"), before_head);
    assert_eq!(
        fs::read(host.path().join(GIT_INDEX)).expect("host index after refusal"),
        before_index
    );
    assert!(staged.exists());
    assert!(host.path().join(STAGE_INDEX_BASELINE).exists());
    assert!(!host.path().join(RECONCILE_JOURNAL).exists());
}

#[test]
fn failed_head_update_keeps_the_host_index() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    advance_staged_guest(&staged);
    let mut guest_index = Index::open(&staged.join(GIT_INDEX)).expect("guest index");
    guest_index.clear().expect("clear guest index");
    guest_index.write().expect("write guest index");
    let host = Repository::open(&fixture.identity.canonical_path).expect("host worktree");
    let before_index = fs::read(host.path().join(GIT_INDEX)).expect("host index");
    let before_head = fs::read(host.path().join(GIT_HEAD)).expect("host head");
    fs::write(host.path().join(GIT_HEAD_LOCK), b"occupied").expect("head lock");
    let result = git_engine::reconcile_microvm_worktree_gitdir(&fixture.identity.canonical_path);
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Reconcile,
            reason: MicroVmRefusal::HarvestRefused
        })
    ));
    assert_eq!(
        fs::read(host.path().join(GIT_INDEX)).expect("host index after refusal"),
        before_index
    );
    assert_eq!(fs::read(host.path().join(GIT_HEAD)).expect("host head after refusal"), before_head);
    assert!(staged.exists());
}

#[test]
fn failed_index_write_restores_the_host_head() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    advance_staged_guest(&staged);
    let host = Repository::open(&fixture.identity.canonical_path).expect("host worktree");
    let before_index = fs::read(host.path().join(GIT_INDEX)).expect("host index");
    let before_head = fs::read(host.path().join(GIT_HEAD)).expect("host head");
    fs::write(host.path().join(GIT_INDEX_LOCK), b"occupied").expect("index lock");
    let result = git_engine::reconcile_microvm_worktree_gitdir(&fixture.identity.canonical_path);
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Reconcile,
            reason: MicroVmRefusal::HarvestRefused
        })
    ));
    assert_eq!(
        fs::read(host.path().join(GIT_INDEX)).expect("host index after refusal"),
        before_index
    );
    assert_eq!(fs::read(host.path().join(GIT_HEAD)).expect("host head after refusal"), before_head);
    assert!(staged.exists());
}

fn simulate_interrupted_reconcile(fixture: &Fixture, write_index: bool) -> git2::Oid {
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    advance_staged_guest(&staged);
    let host = Repository::open(&fixture.identity.canonical_path).expect("host repository");
    let journal = host.path().join(RECONCILE_JOURNAL);
    fs::create_dir(&journal).expect("reconcile journal");
    fs::copy(host.path().join(GIT_HEAD), journal.join("head")).expect("original head backup");
    fs::copy(host.path().join(GIT_INDEX), journal.join(GIT_INDEX)).expect("original index backup");
    fs::write(staged.join("config"), BARE_GUEST_CONFIG).expect("neutral guest config");
    let guest = Repository::open_bare(&staged).expect("guest repository");
    let guest_head = guest.head().expect("guest head").target().expect("guest commit");
    let guest_objects = guest.odb().expect("guest objects");
    let guest_object = guest_objects.read(guest_head).expect("guest commit");
    let host_object = host
        .odb()
        .expect("host objects")
        .write(guest_object.kind(), guest_object.data())
        .expect("imported guest commit");
    assert_eq!(host_object, guest_head);
    host.set_head_detached(guest_head).expect("interrupted head update");
    if write_index {
        let mut guest_index = guest.index().expect("guest index");
        guest_index.clear().expect("clear guest index");
        guest_index.write().expect("write guest index");
        fs::copy(staged.join(GIT_INDEX), host.path().join(GIT_INDEX))
            .expect("interrupted index update");
    }
    guest_head
}

#[test]
fn stage_recovers_a_reconcile_interrupted_after_head_update() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let guest_head = simulate_interrupted_reconcile(&fixture, false);
    let host = Repository::open(&fixture.identity.canonical_path).expect("host repository");
    assert_ne!(
        fs::read(host.path().join(GIT_HEAD)).expect("partial head"),
        fs::read(host.path().join(RECONCILE_JOURNAL).join("head")).expect("original head")
    );
    assert_eq!(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
            .expect("recover and restage"),
        PathBuf::from(GUEST_GIT_DIRECTORY)
    );
    let host = Repository::open(&fixture.identity.canonical_path).expect("recovered host");
    assert_eq!(host.head().expect("recovered head").target(), Some(guest_head));
    assert_eq!(host.index().expect("recovered index").len(), 1);
    assert!(!host.path().join(RECONCILE_JOURNAL).exists());
    assert!(fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY).exists());
}

#[test]
fn stage_recovers_a_reconcile_interrupted_after_index_update() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let guest_head = simulate_interrupted_reconcile(&fixture, true);
    let host = Repository::open(&fixture.identity.canonical_path).expect("partial host");
    assert!(host.index().expect("partial index").is_empty());
    git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("recover and restage");
    let host = Repository::open(&fixture.identity.canonical_path).expect("recovered host");
    assert_eq!(host.head().expect("recovered head").target(), Some(guest_head));
    assert!(host.index().expect("recovered index").is_empty());
    assert!(!host.path().join(RECONCILE_JOURNAL).exists());
}

#[test]
fn stage_finishes_a_committed_reconcile_before_restaging() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let host = Repository::open(&fixture.identity.canonical_path).expect("host repository");
    let journal = host.path().join(RECONCILE_JOURNAL);
    fs::create_dir(&journal).expect("reconcile journal");
    fs::write(journal.join(RECONCILE_COMPLETE), b"complete\n").expect("completion marker");
    git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("finish cleanup and restage");
    assert!(!journal.exists());
    assert!(fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY).exists());
}

fn orphan_stage_index_baseline(fixture: &Fixture) -> PathBuf {
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    fs::remove_dir_all(&staged).expect("interrupted guest install");
    let host = Repository::open(&fixture.identity.canonical_path).expect("host repository");
    let baseline = host.path().join(STAGE_INDEX_BASELINE);
    assert!(baseline.is_file());
    baseline
}

#[test]
fn stage_recovers_a_baseline_orphaned_before_guest_install() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let baseline = orphan_stage_index_baseline(&fixture);
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    assert_eq!(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
            .expect("recover orphaned baseline and restage"),
        PathBuf::from(GUEST_GIT_DIRECTORY)
    );
    assert!(staged.is_dir());
    assert!(baseline.is_file());
    assert_eq!(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
            .expect("restaged guest is reusable"),
        PathBuf::from(GUEST_GIT_DIRECTORY)
    );
}

#[test]
fn discard_recovers_a_baseline_orphaned_after_guest_removal() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let baseline = orphan_stage_index_baseline(&fixture);
    share.discard_unstarted().expect("finish interrupted discard");
    assert!(!baseline.exists());
    assert!(!baseline.with_file_name(STAGE_DISCARD_MARKER).exists());
    assert!(!fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY).exists());
    git_engine::discard_unstarted_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("repeated discard is idempotent");
    let inspection = git_engine::inspect_agent_worktree(
        fixture.checkout.to_str().expect("checkout path"),
        &fixture.identity,
    )
    .expect("inspect worktree");
    assert!(!inspection.dirty);
}

#[test]
fn stage_completes_a_discard_interrupted_during_guest_removal() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let host = Repository::open(&fixture.identity.canonical_path).expect("host repository");
    let baseline = host.path().join(STAGE_INDEX_BASELINE);
    let marker = host.path().join(STAGE_DISCARD_MARKER);
    fs::rename(&baseline, &marker).expect("discard intent");
    fs::remove_file(staged.join(GIT_HEAD)).expect("partial guest removal");
    git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("finish discard and restage");
    assert!(!marker.exists());
    assert!(baseline.is_file());
    assert!(staged.join(GIT_HEAD).is_file());
}

#[test]
fn stage_finishes_a_committed_reconcile_after_baseline_removal() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let baseline = orphan_stage_index_baseline(&fixture);
    fs::remove_file(&baseline).expect("baseline removed before journal retirement");
    let journal = baseline.with_file_name(RECONCILE_JOURNAL);
    fs::create_dir(&journal).expect("reconcile journal");
    fs::write(journal.join(RECONCILE_COMPLETE), b"complete\n").expect("completion marker");
    git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("retire journal and restage");
    assert!(!journal.exists());
    assert!(baseline.is_file());
    assert!(fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY).is_dir());
}

#[test]
fn stage_refuses_an_orphaned_baseline_that_is_not_a_digest_file() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let baseline = orphan_stage_index_baseline(&fixture);
    fs::write(&baseline, b"foreign").expect("foreign baseline");
    assert_unsafe(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path),
        MicroVmStage::Artifact,
    );
    assert_eq!(fs::read(&baseline).expect("baseline kept"), b"foreign");
    fs::remove_file(&baseline).expect("drop foreign baseline");
    fs::create_dir(&baseline).expect("baseline directory");
    assert_unsafe(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path),
        MicroVmStage::Artifact,
    );
    assert!(baseline.is_dir());
    assert!(!fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY).exists());
}

#[test]
fn stage_refuses_a_discard_marker_beside_a_live_baseline() {
    let fixture = Fixture::new();
    let _share = fixture.share();
    let staged = fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let host = Repository::open(&fixture.identity.canonical_path).expect("host repository");
    let baseline = host.path().join(STAGE_INDEX_BASELINE);
    let marker = host.path().join(STAGE_DISCARD_MARKER);
    fs::copy(&baseline, &marker).expect("conflicting discard marker");
    assert_unsafe(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path),
        MicroVmStage::Artifact,
    );
    assert!(staged.join(GIT_HEAD).is_file());
    assert!(baseline.is_file());
    assert!(marker.is_file());
}

#[test]
fn stage_removes_an_interrupted_temporary_repository_before_reuse() {
    let fixture = Fixture::new();
    let pending = fixture.identity.canonical_path.join(STAGE_PENDING_DIRECTORY);
    let orphan = pending.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    fs::create_dir(&pending).expect("pending stage");
    fs::write(pending.join(STAGE_PENDING_MARKER), b"pending\n").expect("pending marker");
    fs::create_dir(&orphan).expect("orphaned guest repository");
    fs::write(orphan.join(GIT_HEAD), b"incomplete\n").expect("partial guest HEAD");
    git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("recover pending stage");
    assert!(!pending.exists());
    assert!(fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY).is_dir());
    git_engine::discard_unstarted_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("discard installed stage");
    assert!(!pending.exists());
    assert!(!fixture.identity.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY).exists());
}

#[test]
fn stage_removes_an_incomplete_pending_marker_before_guest_init() {
    let fixture = Fixture::new();
    let pending = fixture.identity.canonical_path.join(STAGE_PENDING_DIRECTORY);
    fs::create_dir(&pending).expect("pending stage");
    fs::write(pending.join(STAGE_PENDING_MARKER), b"pen").expect("partial marker");
    git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path)
        .expect("recover partial pending marker");
    assert!(!pending.exists());
}

#[test]
fn stage_preserves_unmarked_temporary_repository() {
    let fixture = Fixture::new();
    let pending = fixture.identity.canonical_path.join(STAGE_PENDING_DIRECTORY);
    fs::create_dir(&pending).expect("foreign directory");
    fs::write(pending.join("user-data"), b"preserve").expect("foreign data");
    assert_unsafe(
        git_engine::stage_microvm_worktree_gitdir(&fixture.identity.canonical_path),
        MicroVmStage::Artifact,
    );
    assert_eq!(fs::read(pending.join("user-data")).expect("foreign data retained"), b"preserve");
}

fn copy_guest_gitdir(source: &Path, target: &Path) {
    fs::create_dir(target).expect("guest gitdir");
    let entries: Vec<_> = fs::read_dir(source)
        .expect("staged gitdir")
        .map(|entry| entry.expect("staged entry"))
        .collect();
    for entry in entries {
        let path = entry.path();
        let destination = target.join(entry.file_name());
        if entry.file_type().expect("staged type").is_dir() {
            copy_guest_gitdir(&path, &destination);
        } else {
            fs::copy(&path, &destination).expect("copy staged file");
        }
    }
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
        assert_unsafe(share.revalidate(), MicroVmStage::ShareRevalidation);
        assert_unsafe(
            share.reader().read(Path::new(INITIAL_FILE)),
            MicroVmStage::ShareRevalidation,
        );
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
        let stage =
            if path.is_absolute() { MicroVmStage::Mount } else { MicroVmStage::ShareRevalidation };
        assert_unsafe(share.reader().read(&path), stage);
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
        &live_guest::fresh_session_id(),
    )
    .expect("native guest");
    guest.command("write-share").expect("guest writes shared files");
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
    guest.command("escape").expect("guest escape probe");
    assert_unsafe(share.reader().read(Path::new("escape")), MicroVmStage::ShareRevalidation);
    assert_unsafe(
        share.reader().read(Path::new("../checkout/README.md")),
        MicroVmStage::ShareRevalidation,
    );
    let moved = fixture.identity.canonical_path.with_extension("removed");
    fs::rename(&fixture.identity.canonical_path, &moved).expect("detach live worktree");
    fs::remove_dir_all(&moved).expect("remove live worktree");
    assert_unsafe(share.revalidate(), MicroVmStage::ShareRevalidation);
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
    let transfer = copy_repository_files_with_hooks(
        &fixture,
        &source,
        TransferTarget::RealRepository,
        || {},
        || {},
        || {},
    );
    let files = transfer.manifest.files.len();
    let bytes = transfer.manifest.bytes;
    assert!(files > 0);
    assert!(bytes > 0);
    let root = live_guest::external_scratch_root();
    let guest = live_guest::LiveGuest::start(
        &fixture.identity.canonical_path,
        &root,
        &live_guest::fresh_session_id(),
    )
    .expect("native guest");
    let output = guest.command("transfer").expect("guest transfer probe");
    let report = String::from_utf8(output).expect("throughput report");
    let expected = format!("files={files} bytes={bytes} elapsed_ns=");
    let elapsed_ns = report
        .trim()
        .strip_prefix(&expected)
        .expect("matching throughput report")
        .parse::<u64>()
        .expect("elapsed nanoseconds");
    assert!(elapsed_ns > 0);
    verify_transfer_output(
        &fixture.identity.canonical_path.join("transfer-output"),
        &transfer.manifest,
    )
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
    let result = std::panic::catch_unwind(|| copy_repository_files(&fixture, &fixture.checkout));
    assert!(result.is_err());
    assert_ne!(fs::read(outside.join("payload")).ok(), Some(b"tracked".to_vec()));
    assert_eq!(fs::read(outside.join("payload")).expect("outside payload"), secret);
}

#[test]
fn repository_fixture_rejects_symlinked_index_file() {
    let fixture = Fixture::new();
    let outside = fixture.checkout.parent().expect("fixture root").join("outside-file");
    fs::write(&outside, b"outside secret").expect("outside file");
    fs::remove_file(fixture.checkout.join(INITIAL_FILE)).expect("remove tracked file");
    symlink(&outside, fixture.checkout.join(INITIAL_FILE)).expect("replace tracked file");
    let result = std::panic::catch_unwind(|| copy_repository_files(&fixture, &fixture.checkout));
    assert!(result.is_err());
    assert_eq!(fs::read(&outside).expect("outside file"), b"outside secret");
}

#[test]
fn repository_fixture_uses_original_root_after_source_path_swap() {
    let fixture = Fixture::new();
    let moved = fixture.checkout.with_extension("moved");
    let outside = b"replacement repository bytes";
    let transfer = copy_repository_files_with_hooks(
        &fixture,
        &fixture.checkout,
        TransferTarget::FixtureCopy,
        || {},
        || {
            fs::rename(&fixture.checkout, &moved).expect("move source repository");
            fs::create_dir(&fixture.checkout).expect("replace source repository");
            fs::write(fixture.checkout.join(INITIAL_FILE), outside)
                .expect("replacement tracked file");
        },
        || {},
    );
    let transfer_path = transfer.path();
    let relative = transfer_path.strip_prefix(&fixture.checkout).expect("relative fixture");
    assert_eq!(
        fs::read(moved.join(relative).join(INITIAL_FILE)).expect("copied file"),
        INITIAL_FILE_BYTES
    );
    assert_ne!(
        fs::read(fixture.checkout.join(INITIAL_FILE)).expect("replacement file"),
        INITIAL_FILE_BYTES
    );
}

#[test]
fn repository_fixture_writes_through_held_directory_after_parent_swap() {
    let fixture = Fixture::new();
    let moved = fixture.identity.canonical_path.with_extension("moved");
    let checkout_entries: BTreeSet<_> = fs::read_dir(&fixture.checkout)
        .expect("checkout entries")
        .map(|entry| entry.expect("checkout entry").file_name())
        .collect();
    assert!(!checkout_entries.is_empty());
    let transfer = copy_repository_files_with_hooks(
        &fixture,
        &fixture.checkout,
        TransferTarget::FixtureCopy,
        || {},
        || {},
        || {
            fs::rename(&fixture.identity.canonical_path, &moved).expect("move destination parent");
            symlink(&fixture.checkout, &fixture.identity.canonical_path)
                .expect("replace parent with checkout symlink");
        },
    );
    let published = File::from(
        openat(
            &transfer.destination.directory,
            PUBLISHED_DIRECTORY,
            DIRECTORY_FLAGS,
            Mode::empty(),
        )
        .expect("published directory through held descriptor"),
    );
    let mut copied = open_anchored_file(&published, Path::new(INITIAL_FILE))
        .expect("copied file through held descriptor");
    let mut bytes = Vec::new();
    copied.read_to_end(&mut bytes).expect("copied bytes");
    assert_eq!(bytes, INITIAL_FILE_BYTES);
    let mode = transfer
        .destination
        .directory
        .metadata()
        .expect("held destination metadata")
        .permissions()
        .mode();
    assert_eq!(mode & PERMISSION_BITS_MASK, PRIVATE_DIRECTORY_MODE_BITS);
    let transfer_path = transfer.path();
    let relative =
        transfer_path.strip_prefix(&fixture.identity.canonical_path).expect("relative fixture");
    assert_eq!(
        fs::read(moved.join(relative).join(INITIAL_FILE)).expect("moved fixture file"),
        INITIAL_FILE_BYTES
    );
    let after: BTreeSet<_> = fs::read_dir(&fixture.checkout)
        .expect("checkout after transfer")
        .map(|entry| entry.expect("checkout entry").file_name())
        .collect();
    assert_eq!(after, checkout_entries);
}

#[test]
fn repository_fixture_refuses_caller_destination_path() {
    let fixture = Fixture::new();
    let requested = fixture.checkout.join(FIXTURE_COPY_DIRECTORY);
    let result = fixture.transfer_directory(TransferTarget::FixtureCopy, Some(&requested));
    assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::InvalidInput));
    assert!(!requested.exists());
    assert!(!fixture.identity.canonical_path.join(FIXTURE_COPY_DIRECTORY).exists());
}

#[test]
fn repository_fixture_uses_held_index_during_transient_source_swap() {
    let fixture = Fixture::new();
    fs::write(fixture.checkout.join(UNTRACKED_FILE), UNTRACKED_FILE_BYTES)
        .expect("untracked original file");
    let moved = fixture.checkout.with_extension("moved");
    let transfer = copy_repository_files_with_hooks(
        &fixture,
        &fixture.checkout,
        TransferTarget::FixtureCopy,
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
    );
    assert!(!transfer.manifest.files.is_empty());
    assert!(transfer.manifest.files.contains_key(Path::new(INITIAL_FILE)));
    assert!(!transfer.manifest.files.contains_key(Path::new(UNTRACKED_FILE)));
    assert_eq!(
        fs::read(transfer.path().join(INITIAL_FILE)).expect("original file"),
        INITIAL_FILE_BYTES
    );
    assert!(!transfer.path().join(UNTRACKED_FILE).exists());
}

#[test]
fn repository_fixture_reads_linked_worktree_index() {
    let fixture = Fixture::new();
    let transfer = copy_repository_files(&fixture, &fixture.identity.canonical_path);
    assert!(!transfer.manifest.files.is_empty());
    assert!(transfer.manifest.files.contains_key(Path::new(INITIAL_FILE)));
    assert_eq!(
        fs::read(transfer.path().join(INITIAL_FILE)).expect("linked worktree file"),
        INITIAL_FILE_BYTES
    );
}

#[test]
fn transfer_output_verification_rejects_corruption_and_omission() {
    let fixture = Fixture::new();
    let transfer = copy_repository_files(&fixture, &fixture.checkout);
    assert!(!transfer.manifest.files.is_empty());
    let output = fixture.identity.canonical_path.join("transfer-output");
    fs::create_dir(&output).expect("output directory");
    fs::copy(transfer.path().join(INITIAL_FILE), output.join(INITIAL_FILE)).expect("guest copy");
    verify_transfer_output(&output, &transfer.manifest).expect("matching output");
    fs::write(output.join(INITIAL_FILE), b"corrupt\n").expect("corrupt output");
    assert!(verify_transfer_output(&output, &transfer.manifest).is_err());
    fs::remove_file(output.join(INITIAL_FILE)).expect("omit output");
    assert!(verify_transfer_output(&output, &transfer.manifest).is_err());
    symlink(transfer.path().join(INITIAL_FILE), output.join(INITIAL_FILE)).expect("link output");
    assert!(verify_transfer_output(&output, &transfer.manifest).is_err());
}

fn copy_repository_files(fixture: &Fixture, source: &Path) -> TransferCopy {
    copy_repository_files_with_hooks(
        fixture,
        source,
        TransferTarget::FixtureCopy,
        || {},
        || {},
        || {},
    )
}

fn copy_repository_files_with_hooks(
    fixture: &Fixture,
    source: &Path,
    target: TransferTarget,
    before_index: impl FnOnce(),
    after_index: impl FnOnce(),
    after_destination_open: impl FnOnce(),
) -> TransferCopy {
    let directory =
        File::from(open(source, DIRECTORY_FLAGS, Mode::empty()).expect("repository directory"));
    let git_directory = open_git_directory(&directory);
    let destination =
        fixture.transfer_directory(target, None).expect("private transfer destination");
    before_index();
    let mut source_index = File::from(
        openat(&git_directory, GIT_INDEX, FILE_FLAGS, Mode::empty())
            .expect("repository index file"),
    );
    assert!(source_index.metadata().expect("index metadata").is_file());
    let mut snapshot = tempfile::NamedTempFile::new().expect("index snapshot");
    io::copy(&mut source_index, &mut snapshot).expect("snapshot repository index");
    let index = Index::open(snapshot.path()).expect("snapshot index");
    assert!(!index.is_empty());
    after_index();
    after_destination_open();
    mkdirat(&destination.directory, STAGING_DIRECTORY, PRIVATE_DIRECTORY_MODE)
        .expect("staged fixture directory");
    let staging_directory = File::from(
        openat(&destination.directory, STAGING_DIRECTORY, DIRECTORY_FLAGS, Mode::empty())
            .expect("held staged directory"),
    );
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
    staging_directory
        .set_permissions(fs::Permissions::from_mode(EXECUTABLE_MODE))
        .expect("staged fixture permissions");
    renameat(
        &destination.directory,
        STAGING_DIRECTORY,
        &destination.directory,
        PUBLISHED_DIRECTORY,
    )
    .expect("publish fixture directory");
    TransferCopy { destination, manifest: TransferManifest { files, bytes } }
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

fn open_anchored_directory(directory: &File, relative: &Path) -> io::Result<File> {
    let mut current = directory.try_clone()?;
    let mut population = 0;
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path"));
        };
        current = File::from(openat(&current, name, DIRECTORY_FLAGS, Mode::empty())?);
        population += 1;
    }
    if population == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty relative path"));
    }
    Ok(current)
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

const STAGED_BUNDLE_MODE: RawMode = 0o444;
const STAGED_BLOB_MULTIPLE: usize = 4;
const STAGED_BLOB_FILL: u8 = 0xA5;
const STAGED_PATH: &str = "src/lib.rs";
const STAGED_INSTRUCTIONS: &str = "Resolve the conflict";
const TAMPERED_DIGEST_CHARACTER: char = '0';
const EXISTING_BUNDLE_BYTES: &[u8] = b"worktree bundle bytes";
const ATOMIC_BUNDLE_BYTES: &[u8] = b"verified bundle bytes";
const UNVERIFIED_BUNDLE_BYTES: &[u8] = b"unverified replacement bytes";
const LEGACY_STAGED_BUNDLE_FILE: &str = ".gitvane-conflict-bundle.json";
const TEST_STAGED_BUNDLE_FILE: &str = ".gitvane-staged-bundle-test";
const SECOND_STAGED_BUNDLE_FILE: &str = ".gitvane-staged-bundle-second";
const TEMPORARY_STAGED_FILE_PREFIX: &str = ".gitvane-staged-";
const DISPLACED_STAGED_FILE: &str = "displaced-staged-bundle";
const ALTERED_BUNDLE_MODE: u32 = 0o644;
const ALTERED_BYTE: u8 = b'A';
const ALTERED_REPLACEMENT_BYTE: u8 = b'B';

fn staged_reference(stdin: &[u8]) -> ConflictBundleFile {
    let parsed: serde_json::Value = serde_json::from_slice(stdin).expect("stdin json");
    serde_json::from_value(parsed["conflictBundleFile"].clone()).expect("bundle reference")
}

fn staged_path(root: &Path, reference: &ConflictBundleFile) -> PathBuf {
    let name = Path::new(&reference.path).file_name().expect("bundle name");
    assert!(name.to_string_lossy().starts_with(STAGED_CONFLICT_BUNDLE_FILE_PREFIX));
    root.join(name)
}

fn assert_staged_mismatch(
    result: shared_errors::Result<()>,
    reference: &ConflictBundleFile,
    actual: &str,
    actual_len: usize,
) {
    let error = result.expect_err("staged bundle mismatch refused");
    let message = error.to_string();
    let Error::ConflictAgentRefused {
        reason:
            ConflictAgentRefusal::StagedBundleMismatch {
                path,
                expected_sha256,
                actual_sha256,
                expected_bytes,
                actual_bytes,
            },
    } = &error
    else {
        panic!("expected a staged bundle mismatch, got {error:?}");
    };
    assert_eq!(path, &reference.path);
    assert_eq!(expected_sha256, &reference.sha256);
    assert_eq!(actual_sha256, actual);
    assert_eq!(*expected_bytes, reference.bytes);
    assert_eq!(*actual_bytes, actual_len);
    assert_ne!(expected_sha256, actual_sha256);
    assert!(message.contains(&reference.path));
    assert!(message.contains(&reference.sha256));
    assert!(message.contains(actual));
}

fn staged_blob() -> Vec<u8> {
    vec![STAGED_BLOB_FILL; MAX_INPUT_BYTES * STAGED_BLOB_MULTIPLE]
}

fn staged_input() -> AgentRunInput {
    staged_input_with_blob(staged_blob())
}

fn staged_input_with_blob(content: Vec<u8>) -> AgentRunInput {
    let bundle = ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new("stack-2074".to_owned()),
            operation_id: StackOperationId::new("operation-2074".to_owned()),
            branch_name: "feature/conflict".to_owned(),
        },
        vec![ConflictAgentPath {
            path: STAGED_PATH.to_owned(),
            stages: ConflictAgentStages {
                ancestor: Some(ConflictBlob {
                    oid: "ancestor".to_owned(),
                    mode: 0o100644,
                    content,
                }),
                ours: None,
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle");
    AgentRunInput::new(BoundedText::new(STAGED_INSTRUCTIONS.to_owned()).expect("text"), vec![])
        .expect("input")
        .with_conflict_bundle(bundle)
}

#[test]
fn staged_conflict_bundle_above_the_stdin_limit_is_read_only_digest_verified_and_removed() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    assert!(stdin.len() < MAX_INPUT_BYTES);
    stage_for_launch(&mut share, &input, &stdin).expect("staged bundle");
    let staged = staged_path(&fixture.identity.canonical_path, &staged_reference(&stdin));
    let bytes = fs::read(&staged).expect("staged bytes");
    assert!(bytes.len() > MAX_INPUT_BYTES);
    assert_eq!(
        u64::from(fs::metadata(&staged).expect("staged metadata").permissions().mode() & 0o777),
        u64::from(STAGED_BUNDLE_MODE)
    );
    let reference = describe_conflict_bundle(input.conflict_bundle().expect("bundle"))
        .expect("described bundle");
    assert_eq!(bytes.len(), reference.bytes);
    assert_eq!(format!("{:x}", Sha256::digest(&bytes)), reference.sha256);
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("staged json");
    assert_eq!(
        parsed["paths"][0]["stages"]["ancestor"]["content"],
        STANDARD.encode(staged_blob()).as_str()
    );
    assert_eq!(parsed["paths"][0]["path"], STAGED_PATH);
    drop(share);
    assert!(!staged.exists());
}

#[test]
fn staged_conflict_bundle_with_a_tampered_digest_is_refused_and_removed() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let bundle = input.conflict_bundle().expect("bundle");
    let mut reference: ConflictBundleFile = describe_conflict_bundle(bundle).expect("reference");
    let tampered = if reference.sha256.starts_with(TAMPERED_DIGEST_CHARACTER) { "1" } else { "0" };
    reference.sha256.replace_range(..1, tampered);
    let produced = describe_conflict_bundle(bundle).expect("produced");
    assert_staged_mismatch(
        stage_conflict_bundle(&mut share, bundle, &reference),
        &reference,
        &produced.sha256,
        produced.bytes,
    );
    assert!(!staged_path(&fixture.identity.canonical_path, &reference).exists());
}

#[test]
fn staged_conflict_bundle_altered_after_staging_is_refused_naming_path_and_both_digests() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("staged bundle");
    verify_staged_for_launch(&mut share, &input, &stdin).expect("unaltered bundle verifies");
    let reference = staged_reference(&stdin);
    let staged = staged_path(&fixture.identity.canonical_path, &reference);
    let mut altered = fs::read(&staged).expect("staged bytes");
    let middle = altered.len() / 2;
    altered[middle] =
        if altered[middle] == ALTERED_BYTE { ALTERED_REPLACEMENT_BYTE } else { ALTERED_BYTE };
    fs::set_permissions(&staged, fs::Permissions::from_mode(ALTERED_BUNDLE_MODE))
        .expect("writable staged bundle");
    fs::write(&staged, &altered).expect("altered staged bundle");
    let altered_sha256 = format!("{:x}", Sha256::digest(&altered));
    assert_eq!(altered.len(), reference.bytes);
    assert_staged_mismatch(
        verify_staged_for_launch(&mut share, &input, &stdin),
        &reference,
        &altered_sha256,
        altered.len(),
    );
    assert!(!staged.exists());
}

#[test]
fn staged_conflict_bundle_removed_after_staging_is_refused_naming_path_and_both_digests() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("staged bundle");
    verify_staged_for_launch(&mut share, &input, &stdin).expect("unaltered bundle verifies");
    let reference = staged_reference(&stdin);
    let staged = staged_path(&fixture.identity.canonical_path, &reference);
    fs::remove_file(&staged).expect("removed staged bundle");
    assert_staged_mismatch(
        verify_staged_for_launch(&mut share, &input, &stdin),
        &reference,
        &format!("{:x}", Sha256::digest(b"")),
        0,
    );
    assert!(!staged.exists());
    stage_for_launch(&mut share, &input, &stdin).expect("restaged bundle");
    verify_staged_for_launch(&mut share, &input, &stdin).expect("restaged bundle verifies");
}

#[test]
fn staged_bundle_request_and_guest_refusal_preserve_the_altered_digest() {
    const PREFIX_BYTES: usize = 4;
    const CLI_HEADER_BYTES: usize = 22;
    const LENGTH_BYTES: usize = 8;
    const DIGEST_BYTES: usize = 32;
    const OUTPUT_UPDATES: usize = MIN_GUEST_OUTPUT_UPDATES;
    const RUNTIME: Duration = Duration::from_secs(1);
    const BUNDLE_REQUEST_MAGIC: &[u8] = b"GVT3";
    const MISMATCH_FRAME: &[u8] = b"BND1";
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("staged bundle");
    let reference = staged_reference(&stdin);
    let command = GuestCommandSpec {
        program: "/bin/codex",
        arguments: vec!["exec".to_owned(), "-".to_owned()],
        environment: Vec::new(),
        stdin,
        stdin_mode: GuestStdinMode::ClosedAfterPayload,
        input,
        resume_session: None,
    };
    let request =
        encode_cli_request(&command, RUNTIME, OUTPUT_UPDATES, false).expect("bundle request");
    assert_eq!(
        &request[PREFIX_BYTES..PREFIX_BYTES + BUNDLE_REQUEST_MAGIC.len()],
        BUNDLE_REQUEST_MAGIC
    );
    let length_offset = PREFIX_BYTES + CLI_HEADER_BYTES;
    assert_eq!(
        &request[length_offset..length_offset + LENGTH_BYTES],
        &u64::try_from(reference.bytes).expect("bundle size").to_be_bytes(),
    );
    let staged = staged_path(&fixture.identity.canonical_path, &reference);
    let staged_digest = Sha256::digest(fs::read(&staged).expect("staged bytes"));
    assert_eq!(
        &request[length_offset + LENGTH_BYTES..length_offset + LENGTH_BYTES + DIGEST_BYTES],
        &staged_digest[..],
    );
    let mut altered = fs::read(&staged).expect("staged bytes");
    let middle = altered.len() / 2;
    altered[middle] =
        if altered[middle] == ALTERED_BYTE { ALTERED_REPLACEMENT_BYTE } else { ALTERED_BYTE };
    fs::set_permissions(&staged, fs::Permissions::from_mode(ALTERED_BUNDLE_MODE))
        .expect("writable staged bundle");
    fs::write(&staged, &altered).expect("altered staged bundle");
    let digest = Sha256::digest(&altered);
    let actual_sha256 = format!("{digest:x}");
    assert_eq!(digest.len(), DIGEST_BYTES);
    let mut payload = MISMATCH_FRAME.to_vec();
    payload.extend_from_slice(&u64::try_from(altered.len()).expect("altered size").to_be_bytes());
    payload.extend_from_slice(&digest);
    let mut frame = u32::try_from(payload.len()).expect("frame size").to_be_bytes().to_vec();
    frame.extend_from_slice(&payload);
    let refusal = GuestTaskProtocol::with_output_updates(OUTPUT_UPDATES)
        .expect("protocol")
        .with_bundle_descriptor(Some(reference.clone()))
        .acknowledge(&mut Cursor::new(frame));
    assert_staged_mismatch(refusal, &reference, &actual_sha256, altered.len());
}

#[cfg(target_os = "linux")]
#[test]
fn bundle_above_32_mib_reaches_guest_verification_and_corruption_returns_typed_refusal() {
    const FORMER_LIMIT_BYTES: usize = 32 * 1024 * 1024;
    const RUNTIME: Duration = Duration::from_secs(60);
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input_with_blob(vec![STAGED_BLOB_FILL; FORMER_LIMIT_BYTES]);
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    assert!(stdin.len() < MAX_INPUT_BYTES);
    stage_for_launch(&mut share, &input, &stdin).expect("large staged bundle");
    verify_staged_for_launch(&mut share, &input, &stdin).expect("host verification");
    let reference =
        describe_conflict_bundle(input.conflict_bundle().expect("bundle")).expect("descriptor");
    assert!(reference.bytes > FORMER_LIMIT_BYTES);
    let command = GuestCommandSpec {
        program: "/bin/codex",
        arguments: vec!["exec".to_owned(), "-".to_owned()],
        environment: Vec::new(),
        stdin,
        stdin_mode: GuestStdinMode::ClosedAfterPayload,
        input,
        resume_session: None,
    };
    let request = encode_cli_request(&command, RUNTIME, MIN_GUEST_OUTPUT_UPDATES, false)
        .expect("guest request");
    let request_path = fixture._root.path().join("bundle-request.bin");
    fs::write(&request_path, request).expect("request file");
    let staged = fixture.identity.canonical_path.join(STAGED_CONFLICT_BUNDLE_FILE);
    let harness =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ci/tests/guest_bundle_delivery.py");
    let guest_reply = || {
        let output = std::process::Command::new("python3")
            .arg(&harness)
            .arg(&staged)
            .arg(&request_path)
            .output()
            .expect("guest C harness");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(!output.stdout.is_empty(), "guest response population");
        output.stdout
    };
    let mut protocol = GuestTaskProtocol::with_output_updates(MIN_GUEST_OUTPUT_UPDATES)
        .expect("protocol")
        .with_bundle_descriptor(Some(reference.clone()));
    protocol.acknowledge(&mut Cursor::new(guest_reply())).expect("guest digest verified");
    let mut altered = fs::read(&staged).expect("staged bytes");
    let middle = altered.len() / 2;
    altered[middle] ^= 1;
    fs::set_permissions(&staged, fs::Permissions::from_mode(ALTERED_BUNDLE_MODE))
        .expect("writable staged file");
    fs::write(&staged, &altered).expect("corrupted staged file");
    fs::set_permissions(&staged, fs::Permissions::from_mode(STAGED_BUNDLE_MODE))
        .expect("restored staged mode");
    let actual_sha256 = format!("{:x}", Sha256::digest(&altered));
    assert_eq!(altered.len(), reference.bytes);
    let mut protocol = GuestTaskProtocol::with_output_updates(MIN_GUEST_OUTPUT_UPDATES)
        .expect("protocol")
        .with_bundle_descriptor(Some(reference.clone()));
    assert_staged_mismatch(
        protocol.acknowledge(&mut Cursor::new(guest_reply())),
        &reference,
        &actual_sha256,
        altered.len(),
    );
}

#[test]
fn cli_launch_verifies_the_staged_bundle_before_guest_handoff() {
    const SESSION_SOURCE: &str = include_str!("../../src/microvm/session.rs");
    let launch = SESSION_SOURCE
        .split_once("async fn launch_cli(")
        .expect("CLI launch entry point")
        .1
        .split_once("async fn launch_guest_request(")
        .expect("guest handoff entry point")
        .0;
    let prepare = launch.find("prepare_cli_request(").expect("preparation call");
    let handoff = launch.find("launch_guest_request(").expect("handoff call");
    assert!(prepare < handoff);
    let preparation =
        launch.split_once("async fn prepare_cli_request(").expect("shared CLI preparation").1;
    let stage = preparation.find("stage_for_launch(").expect("stage call");
    let verify = preparation.find("verify_staged_for_launch(").expect("verify call");
    let prepared = preparation.find("Ok((request, bundle_descriptor))").expect("prepared request");
    assert!(stage < verify && verify < prepared);
}

#[test]
fn direct_staging_refuses_an_incorrect_byte_count_before_creating_a_file() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let bundle = input.conflict_bundle().expect("bundle");
    let mut reference = describe_conflict_bundle(bundle).expect("reference");
    reference.bytes += 1;
    assert!(matches!(
        stage_conflict_bundle(&mut share, bundle, &reference),
        Err(Error::ConflictAgentRefused {
            reason: ConflictAgentRefusal::StagedBundleMismatch { expected_bytes, actual_bytes, .. },
        }) if expected_bytes == reference.bytes && actual_bytes + 1 == expected_bytes
    ));
    assert!(!staged_path(&fixture.identity.canonical_path, &reference).exists());
}

#[test]
fn restaging_the_same_conflict_bundle_preserves_the_published_file() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("first staging");
    let staged = staged_path(&fixture.identity.canonical_path, &staged_reference(&stdin));
    let original_inode = fs::metadata(&staged).expect("staged metadata").ino();
    stage_for_launch(&mut share, &input, &stdin).expect("second staging");
    assert!(staged.is_file());
    assert_eq!(fs::metadata(&staged).expect("staged metadata").ino(), original_inode);
    share.revalidate().expect("share still valid");
}

#[test]
fn distinct_references_stage_beside_an_existing_bundle() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let first_stdin = guest_stdin_bytes(&input).expect("first stdin");
    stage_for_launch(&mut share, &input, &first_stdin).expect("first staging");
    let first = staged_path(&fixture.identity.canonical_path, &staged_reference(&first_stdin));
    let second_stdin = guest_stdin_bytes(&input).expect("second stdin");
    stage_for_launch(&mut share, &input, &second_stdin).expect("second staging");
    let second = staged_path(&fixture.identity.canonical_path, &staged_reference(&second_stdin));
    assert_ne!(first, second);
    assert_eq!(fs::read(&first).expect("first bundle"), fs::read(&second).expect("second bundle"));
    drop(share);
    assert!(!first.exists());
    assert!(!second.exists());
}

#[test]
fn staging_preserves_an_existing_worktree_bundle_and_delivers_a_new_one() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let staged = fixture.identity.canonical_path.join(LEGACY_STAGED_BUNDLE_FILE);
    fs::write(&staged, EXISTING_BUNDLE_BYTES).expect("existing worktree file");
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("staged beside existing file");
    let published = staged_path(&fixture.identity.canonical_path, &staged_reference(&stdin));
    assert!(published.is_file());
    assert_eq!(fs::read(&staged).expect("existing file"), EXISTING_BUNDLE_BYTES);
    drop(share);
    assert_eq!(fs::read(&staged).expect("retained worktree file"), EXISTING_BUNDLE_BYTES);
    assert!(!published.exists());
}

#[test]
fn staged_bundle_is_published_after_verification() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let staged = fixture.identity.canonical_path.join(TEST_STAGED_BUNDLE_FILE);
    let digest = format!("{:x}", Sha256::digest(ATOMIC_BUNDLE_BYTES));
    share
        .stage_file(
            TEST_STAGED_BUNDLE_FILE,
            STAGED_BUNDLE_MODE,
            &digest,
            ATOMIC_BUNDLE_BYTES.len(),
            |file| {
                assert!(!staged.exists());
                let split = ATOMIC_BUNDLE_BYTES.len() / 2;
                file.write_all(&ATOMIC_BUNDLE_BYTES[..split])?;
                assert!(!staged.exists());
                let entries: Vec<_> = fs::read_dir(&fixture.identity.canonical_path)?
                    .map(|entry| entry.map(|entry| entry.file_name()))
                    .collect::<io::Result<Vec<_>>>()?;
                assert!(!entries.is_empty());
                assert!(
                    entries.iter().all(|name| !name
                        .to_string_lossy()
                        .starts_with(TEMPORARY_STAGED_FILE_PREFIX))
                );
                file.write_all(&ATOMIC_BUNDLE_BYTES[split..])?;
                assert!(!staged.exists());
                Ok(())
            },
        )
        .expect("atomic staging");
    assert_eq!(fs::read(&staged).expect("published bytes"), ATOMIC_BUNDLE_BYTES);
    assert_eq!(
        u64::from(fs::metadata(&staged).expect("published metadata").permissions().mode() & 0o777),
        u64::from(STAGED_BUNDLE_MODE)
    );
    assert_unsafe(
        share.stage_file(
            TEST_STAGED_BUNDLE_FILE,
            STAGED_BUNDLE_MODE,
            "invalid digest",
            ATOMIC_BUNDLE_BYTES.len(),
            |_| Ok(()),
        ),
        MicroVmStage::Mount,
    );
    assert_eq!(fs::read(&staged).expect("retained bytes"), ATOMIC_BUNDLE_BYTES);
}

#[test]
fn stage_file_refuses_names_outside_the_share() {
    let fixture = Fixture::new();
    let nested = fixture.identity.canonical_path.join("nested");
    fs::create_dir(&nested).expect("nested directory");
    let mut share = fixture.share();
    let outside = fixture
        .identity
        .canonical_path
        .parent()
        .expect("share parent")
        .join("outside-staged-bundle");
    assert!(!outside.exists());
    let digest = format!("{:x}", Sha256::digest(ATOMIC_BUNDLE_BYTES));
    let stage = |share: &mut WorktreeShare, name: &str| {
        share.stage_file(name, STAGED_BUNDLE_MODE, &digest, ATOMIC_BUNDLE_BYTES.len(), |file| {
            file.write_all(ATOMIC_BUNDLE_BYTES)
        })
    };
    assert_unsafe(stage(&mut share, "../outside-staged-bundle"), MicroVmStage::Mount);
    assert_unsafe(stage(&mut share, outside.to_str().expect("outside path")), MicroVmStage::Mount);
    assert_unsafe(stage(&mut share, "nested/bundle"), MicroVmStage::Mount);
    assert_unsafe(stage(&mut share, "."), MicroVmStage::Mount);
    assert_unsafe(stage(&mut share, ".."), MicroVmStage::Mount);
    assert_unsafe(stage(&mut share, "bundle/"), MicroVmStage::Mount);
    assert!(!outside.exists());
    assert!(!nested.join("bundle").exists());
    assert!(!share.has_staged_file("../outside-staged-bundle"));
}

#[test]
fn failed_second_staging_preserves_the_first_published_bundle() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let first = fixture.identity.canonical_path.join(TEST_STAGED_BUNDLE_FILE);
    let second = fixture.identity.canonical_path.join(SECOND_STAGED_BUNDLE_FILE);
    let digest = format!("{:x}", Sha256::digest(ATOMIC_BUNDLE_BYTES));
    share
        .stage_file(
            TEST_STAGED_BUNDLE_FILE,
            STAGED_BUNDLE_MODE,
            &digest,
            ATOMIC_BUNDLE_BYTES.len(),
            |file| file.write_all(ATOMIC_BUNDLE_BYTES),
        )
        .expect("first bundle");
    assert_unsafe(
        share.stage_file(
            SECOND_STAGED_BUNDLE_FILE,
            STAGED_BUNDLE_MODE,
            "invalid digest",
            ATOMIC_BUNDLE_BYTES.len(),
            |file| file.write_all(ATOMIC_BUNDLE_BYTES),
        ),
        MicroVmStage::Mount,
    );
    assert_eq!(fs::read(&first).expect("first bundle remains"), ATOMIC_BUNDLE_BYTES);
    assert!(share.has_staged_file(TEST_STAGED_BUNDLE_FILE));
    assert!(!second.exists());
    share.revalidate().expect("share still valid");
    drop(share);
    assert!(!first.exists());
}

#[test]
fn replacing_the_temporary_name_cannot_publish_unverified_bytes() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let root = &fixture.identity.canonical_path;
    let staged = root.join(TEST_STAGED_BUNDLE_FILE);
    let displaced = root.join(DISPLACED_STAGED_FILE);
    let digest = format!("{:x}", Sha256::digest(ATOMIC_BUNDLE_BYTES));
    let error = share
        .stage_file(
            TEST_STAGED_BUNDLE_FILE,
            STAGED_BUNDLE_MODE,
            &digest,
            ATOMIC_BUNDLE_BYTES.len(),
            |file| {
                file.write_all(ATOMIC_BUNDLE_BYTES)?;
                let directories: Vec<_> = fs::read_dir(root.parent().expect("share parent"))?
                    .map(|entry| entry.map(|entry| entry.path()))
                    .collect::<io::Result<Vec<_>>>()?
                    .into_iter()
                    .filter(|path| {
                        path.file_name()
                            .expect("directory name")
                            .to_string_lossy()
                            .starts_with(".gitvane-staging-")
                    })
                    .collect();
                assert_eq!(directories.len(), 1);
                let temporaries: Vec<_> = fs::read_dir(&directories[0])?
                    .map(|entry| entry.map(|entry| entry.path()))
                    .collect::<io::Result<Vec<_>>>()?
                    .into_iter()
                    .filter(|path| {
                        path.file_name()
                            .expect("temporary name")
                            .to_string_lossy()
                            .starts_with(TEMPORARY_STAGED_FILE_PREFIX)
                    })
                    .collect();
                assert_eq!(temporaries.len(), 1);
                fs::rename(&temporaries[0], &displaced)?;
                fs::write(&temporaries[0], UNVERIFIED_BUNDLE_BYTES)?;
                Ok(())
            },
        )
        .expect_err("replaced temporary path");
    assert!(matches!(
        error.root_cause(),
        Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        }
    ));
    assert!(!staged.exists());
    assert!(!share.has_staged_file(TEST_STAGED_BUNDLE_FILE));
    assert_eq!(fs::read(&displaced).expect("verified source"), ATOMIC_BUNDLE_BYTES);
}

#[test]
fn failed_staged_bundle_cleanup_remains_retryable() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("staged bundle");
    let name = staged_reference(&stdin);
    let staged = staged_path(&fixture.identity.canonical_path, &name);
    let displaced = fixture.identity.canonical_path.join("displaced-conflict-bundle");
    fs::rename(&staged, &displaced).expect("displace staged bundle");
    symlink(&displaced, &staged).expect("replacement symlink");
    assert_unsafe(share.release(), MicroVmStage::Mount);
    assert!(share.has_staged_file(staged.file_name().expect("name").to_str().expect("utf8")));
    assert!(fs::symlink_metadata(&staged).expect("replacement entry").file_type().is_symlink());
    fs::remove_file(&staged).expect("remove replacement");
    fs::rename(&displaced, &staged).expect("restore staged bundle");
    share.release().expect("retry cleanup");
    assert!(!share.has_staged_file(staged.file_name().expect("name").to_str().expect("utf8")));
    assert!(!staged.exists());
}

#[test]
fn launch_without_a_conflict_bundle_stages_nothing() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input =
        AgentRunInput::new(BoundedText::new(STAGED_INSTRUCTIONS.to_owned()).expect("text"), vec![])
            .expect("input");
    let stdin = guest_stdin_bytes(&input).expect("guest stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("no-op staging");
    let entries: Vec<_> = fs::read_dir(&fixture.identity.canonical_path)
        .expect("worktree entries")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert!(!entries.is_empty());
    assert!(
        !entries
            .iter()
            .any(|name| name.to_string_lossy().starts_with(STAGED_CONFLICT_BUNDLE_FILE_PREFIX))
    );
    verify_staged_for_launch(&mut share, &input, &stdin).expect("nothing to verify");
}

#[test]
fn staged_bundle_publication_collision_preserves_the_new_destination() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let staged = fixture.identity.canonical_path.join(TEST_STAGED_BUNDLE_FILE);
    let digest = format!("{:x}", Sha256::digest(ATOMIC_BUNDLE_BYTES));
    assert_unsafe(
        share.stage_file(
            TEST_STAGED_BUNDLE_FILE,
            STAGED_BUNDLE_MODE,
            &digest,
            ATOMIC_BUNDLE_BYTES.len(),
            |file| {
                file.write_all(ATOMIC_BUNDLE_BYTES)?;
                fs::write(&staged, UNVERIFIED_BUNDLE_BYTES)
            },
        ),
        MicroVmStage::Mount,
    );
    let private = share.staged_directory_for_test().expect("private staging");
    share.release().expect("release private staging");
    assert!(!private.exists());
    assert_eq!(fs::read(&staged).expect("collision preserved"), UNVERIFIED_BUNDLE_BYTES);
}

#[test]
fn cleanup_captures_and_restores_a_replaced_bundle_without_deleting_it() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("staged bundle");
    let staged = staged_path(&fixture.identity.canonical_path, &staged_reference(&stdin));
    let name = staged.file_name().expect("name").to_str().expect("utf8");
    let displaced = fixture.identity.canonical_path.join(DISPLACED_STAGED_FILE);
    assert_unsafe(
        share.remove_staged_file_with_interleaving_for_test(
            name,
            || {
                fs::rename(&staged, &displaced).expect("displace before capture");
                fs::write(&staged, UNVERIFIED_BUNDLE_BYTES).expect("replacement before capture");
            },
            || {},
        ),
        MicroVmStage::Mount,
    );
    assert_eq!(fs::read(&staged).expect("restored replacement"), UNVERIFIED_BUNDLE_BYTES);
    assert_unsafe(share.release(), MicroVmStage::Mount);
    drop(share);
    assert_eq!(fs::read(&staged).expect("replacement after drop"), UNVERIFIED_BUNDLE_BYTES);
    assert!(displaced.is_file());
}

#[test]
fn cleanup_of_a_captured_bundle_preserves_a_new_shared_name() {
    let fixture = Fixture::new();
    let mut share = fixture.share();
    let input = staged_input();
    let stdin = guest_stdin_bytes(&input).expect("stdin");
    stage_for_launch(&mut share, &input, &stdin).expect("staged bundle");
    let staged = staged_path(&fixture.identity.canonical_path, &staged_reference(&stdin));
    let name = staged.file_name().expect("name").to_str().expect("utf8");
    let private = share.staged_directory_for_test().expect("private staging");
    share
        .remove_staged_file_with_interleaving_for_test(
            name,
            || {},
            || {
                assert!(!staged.exists());
                fs::write(&staged, UNVERIFIED_BUNDLE_BYTES).expect("replacement after capture");
            },
        )
        .expect("captured file cleanup");
    share.release().expect("remaining cleanup");
    drop(share);
    assert!(!private.exists());
    assert_eq!(fs::read(&staged).expect("replacement survives"), UNVERIFIED_BUNDLE_BYTES);
}

#[test]
fn cleanup_restoration_collision_preserves_quarantine_across_retry_and_drop() {
    for clear_collision in [false, true] {
        let fixture = Fixture::new();
        let mut share = fixture.share();
        let input = staged_input();
        let stdin = guest_stdin_bytes(&input).expect("stdin");
        stage_for_launch(&mut share, &input, &stdin).expect("staged bundle");
        let staged = staged_path(&fixture.identity.canonical_path, &staged_reference(&stdin));
        let name = staged.file_name().expect("name").to_str().expect("utf8");
        let displaced = fixture.identity.canonical_path.join(DISPLACED_STAGED_FILE);
        let private = share.staged_directory_for_test().expect("private staging");
        assert!(!private.starts_with(&fixture.identity.canonical_path));
        assert_eq!(fs::metadata(&private).expect("private metadata").mode() & 0o777, 0o700);
        assert_unsafe(
            share.remove_staged_file_with_interleaving_for_test(
                name,
                || {
                    fs::rename(&staged, &displaced).expect("displace original");
                    fs::write(&staged, UNVERIFIED_BUNDLE_BYTES).expect("foreign replacement");
                },
                || {
                    fs::write(&staged, EXISTING_BUNDLE_BYTES).expect("restoration collision");
                },
            ),
            MicroVmStage::Mount,
        );
        let quarantined: Vec<_> = fs::read_dir(&private)
            .expect("private entries")
            .map(|entry| entry.expect("entry").path())
            .collect();
        assert_eq!(quarantined.len(), 1);
        assert_eq!(fs::read(&quarantined[0]).expect("quarantine"), UNVERIFIED_BUNDLE_BYTES);
        assert_unsafe(share.release(), MicroVmStage::Mount);
        if clear_collision {
            fs::remove_file(&staged).expect("clear restoration collision");
            assert_unsafe(share.release(), MicroVmStage::Mount);
            assert_eq!(
                fs::read(&staged).expect("retry restored replacement"),
                UNVERIFIED_BUNDLE_BYTES
            );
            assert!(!quarantined[0].exists());
            fs::remove_file(&staged).expect("remove restored replacement");
            fs::rename(&displaced, &staged).expect("restore owned file");
            share.release().expect("owned cleanup succeeds after recovery");
            assert!(!private.exists());
            assert!(!staged.exists());
            continue;
        }
        drop(share);
        assert_eq!(
            fs::read(&quarantined[0]).expect("retained quarantine"),
            UNVERIFIED_BUNDLE_BYTES
        );
        assert_eq!(fs::read(&staged).expect("retained collision"), EXISTING_BUNDLE_BYTES);
        assert!(displaced.is_file());
    }
}

fn runtime_rejection(share: &WorktreeShare) -> HostFailureCause {
    match share.revalidate() {
        Err(Error::MicroVmHostRejected { cause }) => *cause,
        result => panic!("expected detailed runtime rejection, received {result:?}"),
    }
}

#[test]
fn runtime_owner_rejection_retains_inspection_cause_separately_from_scan() {
    let fixture = Fixture::new();
    let share = fixture.share();
    fs::remove_file(fixture.identity.canonical_path.join(GIT_DIRECTORY))
        .expect("invalidate repository owner pointer");
    let cause = runtime_rejection(&share);
    assert_eq!(cause.phase, MicroVmStage::ShareRevalidation);
    assert_eq!(cause.operation, HostOperation::Owner);
    assert_eq!(cause.predicate, HostPredicate::WorktreeOwner);
    assert_eq!(cause.source, HostFailureSource::WorktreeChanged);
    assert_eq!(cause.relative_path, Vec::<u8>::new());
    assert!(!cause.path_truncated);
}

#[test]
fn runtime_replaced_root_retains_observed_and_expected_identity() {
    let fixture = Fixture::new();
    let share = fixture.share();
    let root = &fixture.identity.canonical_path;
    let held = fs::metadata(root).expect("held root metadata");
    fs::rename(root, root.with_extension("moved")).expect("move held root");
    fs::create_dir(root).expect("replacement root");
    let replacement = fs::metadata(root).expect("replacement metadata");
    assert_ne!(held.ino(), replacement.ino());
    let cause = runtime_rejection(&share);
    assert_eq!(cause.phase, MicroVmStage::ShareRevalidation);
    assert_eq!(cause.operation, HostOperation::PathIdentity);
    assert_eq!(cause.predicate, HostPredicate::SameIdentity);
    assert_eq!(cause.source, HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree));
    assert_eq!(cause.relative_path, Vec::<u8>::new());
    let observed = cause.observed.expect("replacement identity");
    let expected = cause.expected.expect("held identity");
    assert_eq!(observed.inode, Some(replacement.ino()));
    assert_eq!(observed.device, Some(replacement.dev()));
    assert_eq!(observed.owner, Some(replacement.uid()));
    assert_eq!(observed.file_type, Some(HostFileType::Directory));
    assert_eq!(expected.inode, Some(held.ino()));
    assert_eq!(expected.device, Some(held.dev()));
    assert_eq!(expected.owner, Some(held.uid()));
    assert_eq!(expected.file_type, Some(HostFileType::Directory));
}

#[test]
fn runtime_missing_root_retains_os_error_and_open_predicate() {
    let fixture = Fixture::new();
    let share = fixture.share();
    let root = &fixture.identity.canonical_path;
    fs::rename(root, root.with_extension("moved")).expect("detach held root");
    let cause = runtime_rejection(&share);
    assert_eq!(cause.phase, MicroVmStage::ShareRevalidation);
    assert_eq!(cause.operation, HostOperation::PathIdentity);
    assert_eq!(cause.predicate, HostPredicate::Open);
    assert_eq!(cause.source, HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree));
    assert_eq!(cause.os_error, Some(Errno::NOENT.raw_os_error()));
    assert_eq!(cause.relative_path, Vec::<u8>::new());
    assert_eq!(cause.observed, None);
}
