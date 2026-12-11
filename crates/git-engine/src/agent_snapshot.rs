use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use git2::{
    Config, Index, ObjectType, Oid, Reference, Repository, RepositoryInitOptions,
    RepositoryOpenFlags,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::AgentRunId;

use crate::repository::{open_admitted_linked_worktree, open_admitted_linked_worktree_for_write};

const SNAPSHOT_DIRECTORY: &str = "snapshot.git";
const GUEST_DIRECTORY: &str = "guest.git";
pub const MICROVM_WORKTREE_GIT_DIRECTORY: &str = ".gitvane-guest-git";
const MICROVM_WORKTREE_PATH: &str = "/worktree";
const MICROVM_WORKTREE_GIT_FILE: &str = ".git";
const MICROVM_WORKTREE_EXCLUDE: &str =
    ".gitvane-guest-git/\n.gitvane-mount-nonce\n/.gitvane-conflict-bundle-*.json\n";
const OBJECTS_DIRECTORY: &str = "objects";
const ALTERNATES_FILE: &str = "objects/info/alternates";
const CONFIG_FILE: &str = "config";
const HEAD_FILE: &str = "HEAD";
pub(crate) const INDEX_FILE: &str = "index";
pub(crate) const RECONCILE_JOURNAL_DIRECTORY: &str = "gitvane-microvm-reconcile";
const RECONCILE_JOURNAL_PREFIX: &str = "gitvane-microvm-reconcile-pending-";
const RECONCILE_RETIRED_PREFIX: &str = "gitvane-microvm-reconcile-retired-";
const RECONCILE_HEAD_BACKUP: &str = "head";
const RECONCILE_INDEX_BACKUP: &str = "index";
const RECONCILE_COMPLETE_FILE: &str = "complete";
const RECONCILE_COMPLETE_BYTES: &[u8] = b"complete\n";
const STAGE_INDEX_BASELINE: &str = "gitvane-microvm-stage-index";
const STAGE_DISCARD_MARKER: &str = "gitvane-microvm-stage-discard";
const STAGE_PENDING_PREFIX: &str = ".gitvane-microvm-stage-";
const STAGE_PENDING_MARKER: &str = "gitvane-stage-pending";
const STAGE_PENDING_BYTES: &[u8] = b"pending\n";
const COMMONDIR_FILE: &str = "commondir";
const GITDIR_FILE: &str = "gitdir";
const HOOKS_DIRECTORY: &str = "hooks";
const AGENT_REF_PREFIX: &str = "refs/gitvane/agents/";
const NEUTRAL_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = true\n";
const MICROVM_WORKTREE_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = /worktree\n[gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n[user]\n\tname = GitVane Agent\n\temail = gitvane-agent@localhost\n";
const STAGE_WORKTREE_OPERATION: &str = "stage_microvm_worktree_gitdir";
const RECONCILE_WORKTREE_OPERATION: &str = "reconcile_microvm_worktree_gitdir";
const GITLINK_FILEMODE: i32 = 0o160000;
const INDEX_STAGE_MASK: u16 = 0x3000;
const MAX_GUEST_ENTRIES: usize = 1_000_000;
const MAX_ALTERNATE_BYTES: u64 = 4_096;

enum PendingMarker {
    Missing,
    Incomplete,
    Complete,
}

#[derive(Debug, Clone)]
pub struct AgentSnapshotSession {
    directory: PathBuf,
    run_id: AgentRunId,
    base_commit: Oid,
}

impl AgentSnapshotSession {
    pub fn new(directory: PathBuf, run_id: AgentRunId, base_commit: Oid) -> Self {
        Self { directory, run_id, base_commit }
    }
}

#[derive(Debug, Clone)]
pub struct ObjectSnapshot {
    session: AgentSnapshotSession,
    host_gitdir: PathBuf,
    fence: u64,
    object_count: usize,
}

impl ObjectSnapshot {
    pub fn objects_path(&self) -> PathBuf {
        self.session.directory.join(SNAPSHOT_DIRECTORY).join(OBJECTS_DIRECTORY)
    }

    pub fn guest_gitdir_path(&self) -> PathBuf {
        self.session.directory.join(GUEST_DIRECTORY)
    }

    pub fn object_count(&self) -> usize {
        self.object_count
    }
}

pub fn stage_microvm_worktree_gitdir(worktree: &Path) -> Result<PathBuf> {
    let guest_path = PathBuf::from(MICROVM_WORKTREE_PATH).join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let mut source = open_admitted_linked_worktree(worktree, STAGE_WORKTREE_OPERATION)
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    match fs::symlink_metadata(source.path().join(RECONCILE_JOURNAL_DIRECTORY)) {
        Ok(_) => {
            drop(source);
            reconcile_microvm_worktree_gitdir(worktree)?;
            source = open_admitted_linked_worktree(worktree, STAGE_WORKTREE_OPERATION)
                .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
    }
    drop(source);
    let (source, _guard) =
        open_admitted_linked_worktree_for_write(worktree, STAGE_WORKTREE_OPERATION)
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    let head = source
        .head()
        .and_then(|reference| reference.peel_to_commit())
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    let directory = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    recover_interrupted_stage(&source, &directory)?;
    match fs::symlink_metadata(&directory) {
        Ok(metadata) => {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree));
            }
            verify_unstarted_gitdir(&source, &directory, head.id())?;
            return Ok(guest_path);
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree)),
    }
    let pending = tempfile::Builder::new()
        .prefix(STAGE_PENDING_PREFIX)
        .tempdir_in(worktree)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::write(pending.path().join(STAGE_PENDING_MARKER), STAGE_PENDING_BYTES)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::File::open(pending.path().join(STAGE_PENDING_MARKER))
        .and_then(|file| file.sync_all())
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    sync_directory(pending.path())
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    let staged_path = pending.path().join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let mut options = RepositoryInitOptions::new();
    options.bare(true).no_reinit(true).external_template(false);
    let guest = Repository::init_opts(&staged_path, &options)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::write(staged_path.join(CONFIG_FILE), NEUTRAL_CONFIG)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    match fs::remove_dir_all(staged_path.join(HOOKS_DIRECTORY)) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
    }
    copy_graph(&source, &guest, head.id(), MicroVmStage::Artifact)?;
    guest
        .set_head_detached(head.id())
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    let index_baseline = stage_index_digest(&source, MicroVmStage::Artifact)?;
    copy_index(&source, &guest, MicroVmStage::Artifact)?;
    let host_index = source
        .index()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    let guest_index = guest
        .index()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    if !indexes_match(&host_index, &guest_index)
        || stage_index_digest(&source, MicroVmStage::Artifact)? != index_baseline
    {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused));
    }
    fs::write(staged_path.join("info/exclude"), MICROVM_WORKTREE_EXCLUDE)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::write(staged_path.join(CONFIG_FILE), MICROVM_WORKTREE_CONFIG)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    write_stage_index_baseline(&source, &index_baseline)?;
    if fs::rename(&staged_path, &directory).is_err() {
        remove_stage_index_baseline(&source, MicroVmStage::Artifact)?;
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused));
    }
    Ok(guest_path)
}

pub fn discard_unstarted_microvm_worktree_gitdir(worktree: &Path) -> Result<()> {
    let stage = MicroVmStage::Artifact;
    let (source, _guard) =
        open_admitted_linked_worktree_for_write(worktree, STAGE_WORKTREE_OPERATION)
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    let directory = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    recover_interrupted_stage(&source, &directory)?;
    if !guest_directory_present(&directory)? {
        return Ok(());
    }
    let head = source
        .head()
        .and_then(|reference| reference.peel_to_commit())
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    verify_unstarted_gitdir(&source, &directory, head.id())?;
    fs::rename(source.path().join(STAGE_INDEX_BASELINE), source.path().join(STAGE_DISCARD_MARKER))
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    sync_directory(source.path()).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    remove_unstarted_guest_directory(&directory)?;
    remove_host_file(&source, STAGE_DISCARD_MARKER, stage)
}

fn recover_interrupted_stage(host: &Repository, directory: &Path) -> Result<()> {
    let stage = MicroVmStage::Artifact;
    let worktree =
        directory.parent().ok_or_else(|| refused(stage, MicroVmRefusal::UnsafeWorktree))?;
    for entry in
        fs::read_dir(worktree).map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?
    {
        let entry = entry.map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?;
        if !entry.file_name().to_string_lossy().starts_with(STAGE_PENDING_PREFIX) {
            continue;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(refused(stage, MicroVmRefusal::UnsafeWorktree));
        }
        let marker = path.join(STAGE_PENDING_MARKER);
        let marker_state = read_pending_marker(&marker)?;
        let mut marker_entry = false;
        let mut guest_entry = false;
        for child in
            fs::read_dir(&path).map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?
        {
            let child = child.map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?;
            if child.file_name().as_os_str() == std::ffi::OsStr::new(STAGE_PENDING_MARKER) {
                marker_entry = true;
            } else if child.file_name().as_os_str()
                == std::ffi::OsStr::new(MICROVM_WORKTREE_GIT_DIRECTORY)
            {
                let guest = fs::symlink_metadata(child.path())
                    .map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?;
                if !guest.is_dir() || guest.file_type().is_symlink() {
                    return Err(refused(stage, MicroVmRefusal::UnsafeWorktree));
                }
                guest_entry = true;
            } else {
                return Err(refused(stage, MicroVmRefusal::UnsafeWorktree));
            }
        }
        if !matches!(
            (marker_state, marker_entry, guest_entry),
            (PendingMarker::Missing, false, false)
                | (PendingMarker::Incomplete, true, false)
                | (PendingMarker::Complete, true, _)
        ) {
            return Err(refused(stage, MicroVmRefusal::UnsafeWorktree));
        }
        fs::remove_dir_all(&path).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    }
    sync_directory(worktree).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let baseline = host_regular_file(host, STAGE_INDEX_BASELINE)?;
    if host_regular_file(host, STAGE_DISCARD_MARKER)?.is_some() {
        if baseline.is_some() {
            return Err(refused(stage, MicroVmRefusal::UnsafeWorktree));
        }
        remove_unstarted_guest_directory(directory)?;
        return remove_host_file(host, STAGE_DISCARD_MARKER, stage);
    }
    let Some(baseline) = baseline else {
        return Ok(());
    };
    if guest_directory_present(directory)? {
        return Ok(());
    }
    if usize::try_from(baseline.len()).ok() != Some(<Sha256 as Digest>::output_size()) {
        return Err(refused(stage, MicroVmRefusal::UnsafeWorktree));
    }
    remove_host_file(host, STAGE_INDEX_BASELINE, stage)
}

#[cfg(unix)]
fn read_pending_marker(path: &Path) -> Result<PendingMarker> {
    let stage = MicroVmStage::Artifact;
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(PendingMarker::Missing),
        Err(_) => return Err(refused(stage, MicroVmRefusal::UnsafeWorktree)),
    };
    let metadata = file.metadata().map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.len() > STAGE_PENDING_BYTES.len() as u64
    {
        return Err(refused(stage, MicroVmRefusal::UnsafeWorktree));
    }
    let mut bytes = Vec::new();
    let mut bounded = file.take(STAGE_PENDING_BYTES.len() as u64 + 1);
    bounded.read_to_end(&mut bytes).map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?;
    if bytes == STAGE_PENDING_BYTES {
        Ok(PendingMarker::Complete)
    } else {
        Ok(PendingMarker::Incomplete)
    }
}

#[cfg(not(unix))]
fn read_pending_marker(_path: &Path) -> Result<PendingMarker> {
    Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree))
}

fn host_regular_file(host: &Repository, name: &str) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(host.path().join(name)) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(Some(metadata)),
        Ok(_) => Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree)),
    }
}

fn guest_directory_present(directory: &Path) -> Result<bool> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(true),
        Ok(_) => Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree)),
    }
}

fn remove_unstarted_guest_directory(directory: &Path) -> Result<()> {
    let stage = MicroVmStage::Artifact;
    if guest_directory_present(directory)? {
        fs::remove_dir_all(directory)
            .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    }
    let worktree =
        directory.parent().ok_or_else(|| refused(stage, MicroVmRefusal::UnsafeWorktree))?;
    sync_directory(worktree).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))
}

fn verify_unstarted_gitdir(source: &Repository, directory: &Path, head: Oid) -> Result<()> {
    let invalid = || refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree);
    inspect_guest_tree(directory).map_err(|_| invalid())?;
    reject_guest_repository_redirects(directory).map_err(|_| invalid())?;
    match fs::symlink_metadata(directory.join(HOOKS_DIRECTORY)) {
        Ok(_) => return Err(invalid()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(invalid()),
    }
    if fs::read(directory.join(CONFIG_FILE)).map_err(|_| invalid())?
        != MICROVM_WORKTREE_CONFIG.as_bytes()
        || fs::read(directory.join(HEAD_FILE)).map_err(|_| invalid())?
            != format!("{head}\n").as_bytes()
    {
        return Err(invalid());
    }
    let host_index = source.index().map_err(|_| invalid())?;
    let guest_index = Index::open(&directory.join(INDEX_FILE)).map_err(|_| invalid())?;
    if !indexes_match(&host_index, &guest_index) {
        return Err(invalid());
    }
    verify_stage_index_baseline(source).map_err(|_| invalid())?;
    Ok(())
}

pub fn reconcile_microvm_worktree_gitdir(worktree: &Path) -> Result<()> {
    let (host, _guard) =
        open_admitted_linked_worktree_for_write(worktree, RECONCILE_WORKTREE_OPERATION)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let directory = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    recover_interrupted_stage(&host, &directory)?;
    if recover_reconcile_journal(&host, &directory)? {
        return Ok(());
    }
    inspect_guest_tree(&directory)?;
    reject_guest_repository_redirects(&directory)?;
    let alternate = directory.join(ALTERNATES_FILE);
    match fs::symlink_metadata(&alternate) {
        Ok(_) => return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)),
    }
    verify_stage_index_baseline(&host)?;
    let config_path = directory.join(CONFIG_FILE);
    create_reconcile_journal(&host)?;
    let imported = (|| {
        replace_guest_file(&config_path, NEUTRAL_CONFIG.as_bytes())?;
        let guest = Repository::open_bare(&directory)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        let guest_head = guest
            .head()
            .and_then(|reference| reference.peel_to_commit())
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        let host_head = host
            .find_reference(HEAD_FILE)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?
            .peel_to_commit()
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        if guest_head.id() != host_head.id()
            && !guest
                .graph_descendant_of(guest_head.id(), host_head.id())
                .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?
        {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
        }
        copy_graph(&guest, &host, guest_head.id(), MicroVmStage::Reconcile)?;
        let mut imported_index = prepare_index(&guest, &host, MicroVmStage::Reconcile)?;
        host.set_head_detached(guest_head.id())
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        imported_index
            .write()
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        sync_reconcile_host(&host)?;
        replace_guest_file(
            &host.path().join(RECONCILE_JOURNAL_DIRECTORY).join(RECONCILE_COMPLETE_FILE),
            RECONCILE_COMPLETE_BYTES,
        )?;
        Ok(())
    })();
    if let Err(error) = imported {
        recover_reconcile_journal(&host, &directory)?;
        return Err(error);
    }
    fs::remove_dir_all(&directory)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    sync_directory(worktree)?;
    remove_stage_index_baseline(&host, MicroVmStage::Reconcile)?;
    retire_reconcile_journal(&host)
}

fn stage_index_digest(host: &Repository, stage: MicroVmStage) -> Result<Vec<u8>> {
    let mut digest = Sha256::new();
    match fs::read(host.path().join(INDEX_FILE)) {
        Ok(index) => {
            digest.update([1]);
            digest.update(index);
        }
        Err(error) if error.kind() == ErrorKind::NotFound => digest.update([0]),
        Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
    }
    Ok(digest.finalize().to_vec())
}

fn write_stage_index_baseline(host: &Repository, digest: &[u8]) -> Result<()> {
    let stage = MicroVmStage::Artifact;
    let path = host.path().join(STAGE_INDEX_BASELINE);
    let mut pending = tempfile::NamedTempFile::new_in(host.path())
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    pending.write_all(digest).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    pending.as_file().sync_all().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    pending.persist_noclobber(path).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    sync_directory(host.path()).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))
}

fn verify_stage_index_baseline(host: &Repository) -> Result<()> {
    let stage = MicroVmStage::Reconcile;
    let baseline = fs::read(host.path().join(STAGE_INDEX_BASELINE))
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    if baseline != stage_index_digest(host, stage)? {
        return Err(refused(stage, MicroVmRefusal::HarvestRefused));
    }
    Ok(())
}

fn remove_stage_index_baseline(host: &Repository, stage: MicroVmStage) -> Result<()> {
    remove_host_file(host, STAGE_INDEX_BASELINE, stage)
}

fn remove_host_file(host: &Repository, name: &str, stage: MicroVmStage) -> Result<()> {
    match fs::remove_file(host.path().join(name)) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
    }
    sync_directory(host.path()).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))
}

fn create_reconcile_journal(host: &Repository) -> Result<()> {
    let stage = MicroVmStage::Reconcile;
    let gitdir = host.path();
    let journal = gitdir.join(RECONCILE_JOURNAL_DIRECTORY);
    match fs::symlink_metadata(&journal) {
        Ok(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
    }
    let pending = tempfile::Builder::new()
        .prefix(RECONCILE_JOURNAL_PREFIX)
        .tempdir_in(gitdir)
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let head = fs::read(gitdir.join(HEAD_FILE))
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    write_sync_file(&pending.path().join(RECONCILE_HEAD_BACKUP), &head)?;
    match fs::read(gitdir.join(INDEX_FILE)) {
        Ok(index) => write_sync_file(&pending.path().join(RECONCILE_INDEX_BACKUP), &index)?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
    }
    sync_directory(pending.path())?;
    fs::rename(pending.path(), &journal)
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    sync_directory(gitdir)
}

fn recover_reconcile_journal(host: &Repository, guest: &Path) -> Result<bool> {
    let stage = MicroVmStage::Reconcile;
    let journal = host.path().join(RECONCILE_JOURNAL_DIRECTORY);
    match fs::symlink_metadata(&journal) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
    }
    let complete = journal.join(RECONCILE_COMPLETE_FILE);
    let committed = match fs::read(&complete) {
        Ok(bytes) if bytes == RECONCILE_COMPLETE_BYTES => true,
        Ok(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
    };
    if !committed {
        let head = fs::read(journal.join(RECONCILE_HEAD_BACKUP))
            .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
        let index = journal.join(RECONCILE_INDEX_BACKUP);
        match fs::read(&index) {
            Ok(bytes) => replace_guest_file(&host.path().join(INDEX_FILE), &bytes)?,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                match fs::remove_file(host.path().join(INDEX_FILE)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
                }
            }
            Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
        }
        replace_guest_file(&host.path().join(HEAD_FILE), &head)?;
        sync_directory(host.path())?;
        match fs::symlink_metadata(guest) {
            Ok(_) => {
                inspect_guest_tree(guest)?;
                replace_guest_file(&guest.join(CONFIG_FILE), MICROVM_WORKTREE_CONFIG.as_bytes())?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
        }
    } else {
        match fs::remove_dir_all(guest) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
        }
        let worktree =
            guest.parent().ok_or_else(|| refused(stage, MicroVmRefusal::HarvestRefused))?;
        sync_directory(worktree)?;
        remove_stage_index_baseline(host, MicroVmStage::Reconcile)?;
    }
    retire_reconcile_journal(host)?;
    Ok(committed)
}

fn retire_reconcile_journal(host: &Repository) -> Result<()> {
    let stage = MicroVmStage::Reconcile;
    let retired = tempfile::Builder::new()
        .prefix(RECONCILE_RETIRED_PREFIX)
        .tempdir_in(host.path())
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    fs::rename(
        host.path().join(RECONCILE_JOURNAL_DIRECTORY),
        retired.path().join(RECONCILE_JOURNAL_DIRECTORY),
    )
    .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    sync_directory(host.path())?;
    sync_directory(retired.path())?;
    retired.close().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))
}

fn write_sync_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let stage = MicroVmStage::Reconcile;
    let mut file =
        fs::File::create(path).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    file.write_all(bytes).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    file.sync_all().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))
}

fn sync_directory(path: &Path) -> Result<()> {
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))
}

fn sync_reconcile_host(host: &Repository) -> Result<()> {
    let gitdir = host.path();
    fs::File::open(gitdir.join(HEAD_FILE))
        .and_then(|file| file.sync_all())
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    fs::File::open(gitdir.join(INDEX_FILE))
        .and_then(|file| file.sync_all())
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    sync_directory(gitdir)
}

fn copy_index(source: &Repository, destination: &Repository, stage: MicroVmStage) -> Result<()> {
    prepare_index(source, destination, stage)?
        .write()
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))
}

fn prepare_index(
    source: &Repository,
    destination: &Repository,
    stage: MicroVmStage,
) -> Result<Index> {
    let index = source.index().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let mut imported =
        destination.index().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let source_objects =
        source.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let destination_objects =
        destination.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    imported.clear().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    for entry in index.iter() {
        let path = Path::new(
            std::str::from_utf8(&entry.path)
                .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?,
        );
        if path.components().next().is_none()
            || path.components().any(|part| !matches!(part, std::path::Component::Normal(_)))
            || path.starts_with(MICROVM_WORKTREE_GIT_FILE)
            || path.starts_with(MICROVM_WORKTREE_GIT_DIRECTORY)
        {
            return Err(refused(stage, MicroVmRefusal::HarvestRefused));
        }
        if entry.mode != GITLINK_FILEMODE as u32 {
            let object = source_objects
                .read(entry.id)
                .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
            if object.kind() != ObjectType::Blob
                || destination_objects
                    .write(object.kind(), object.data())
                    .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?
                    != entry.id
            {
                return Err(refused(stage, MicroVmRefusal::HarvestRefused));
            }
        }
        imported.add(&entry).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    }
    Ok(imported)
}

fn indexes_match(host: &Index, guest: &Index) -> bool {
    if host.len() != guest.len() {
        return false;
    }
    let mut entries = HashMap::with_capacity(host.len());
    for entry in host.iter() {
        let key = (entry.path, entry.flags & INDEX_STAGE_MASK);
        let value = (entry.id, entry.mode, entry.flags, entry.flags_extended);
        if entries.insert(key, value).is_some() {
            return false;
        }
    }
    for entry in guest.iter() {
        let key = (entry.path, entry.flags & INDEX_STAGE_MASK);
        let value = (entry.id, entry.mode, entry.flags, entry.flags_extended);
        if entries.remove(&key) != Some(value) {
            return false;
        }
    }
    entries.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarvestedRef {
    pub ref_name: String,
    pub target: Oid,
    pub object_count: usize,
}

pub fn create_agent_object_snapshot(
    repo: &Repository,
    session: &AgentSnapshotSession,
    fence: u64,
) -> Result<ObjectSnapshot> {
    if fence == 0 {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::StaleFence));
    }
    let root = canonical_session_root(&session.directory, repo.commondir(), repo.workdir())?;
    repo.find_commit(session.base_commit)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    let snapshot_path = root.join(SNAPSHOT_DIRECTORY);
    match fs::symlink_metadata(&snapshot_path) {
        Ok(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
    }
    let mut options = RepositoryInitOptions::new();
    options.bare(true).no_reinit(true).external_template(false);
    let snapshot = Repository::init_opts(&snapshot_path, &options)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::write(snapshot_path.join(CONFIG_FILE), NEUTRAL_CONFIG)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    match fs::remove_dir_all(snapshot_path.join(HOOKS_DIRECTORY)) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
    }
    let object_count = copy_graph(repo, &snapshot, session.base_commit, MicroVmStage::Artifact)?;
    let host_gitdir = repo
        .commondir()
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    Ok(ObjectSnapshot {
        session: AgentSnapshotSession { directory: root, ..session.clone() },
        host_gitdir,
        fence,
        object_count,
    })
}

pub fn harvest_microvm_ref(
    session: &ObjectSnapshot,
    fence: u64,
    namespace: &str,
) -> Result<HarvestedRef> {
    if fence == 0 || fence != session.fence {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::StaleFence));
    }
    let prefix = format!("{AGENT_REF_PREFIX}{}/", session.session.run_id);
    if !namespace.starts_with(&prefix)
        || namespace.len() == prefix.len()
        || !Reference::is_valid_name(namespace)
    {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    let root = session
        .session
        .directory
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    if root != session.session.directory {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    let guest_path = root.join(GUEST_DIRECTORY);
    inspect_guest_tree(&guest_path)?;
    reject_guest_repository_redirects(&guest_path)?;
    let snapshot_path = root.join(SNAPSHOT_DIRECTORY);
    inspect_guest_tree(&snapshot_path)?;
    neutralize_guest_gitdir(&guest_path, &session.objects_path())?;
    let guest = Repository::open_bare(&guest_path)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let guest_commondir = guest
        .commondir()
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    if guest_commondir != guest_path {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    neutralize(&guest)?;
    let reference = guest
        .find_reference(namespace)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let target = reference
        .target()
        .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    guest
        .find_commit(target)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let quarantine = tempfile::tempdir_in(&root)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let mut options = RepositoryInitOptions::new();
    options.bare(true).no_reinit(true).external_template(false);
    let staged = Repository::init_opts(quarantine.path(), &options)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    neutralize(&staged)?;
    let object_count = copy_graph(&guest, &staged, target, MicroVmStage::Reconcile)?;
    let host = Repository::open_ext(
        &session.host_gitdir,
        RepositoryOpenFlags::NO_SEARCH | RepositoryOpenFlags::NO_DOTGIT,
        &[] as &[&std::ffi::OsStr],
    )
    .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let host_gitdir = host
        .commondir()
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    if host_gitdir != session.host_gitdir {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    neutralize(&host)?;
    let copied = copy_graph(&staged, &host, target, MicroVmStage::Reconcile)?;
    if copied != object_count {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    host.reference(namespace, target, false, "gitvane agent harvest")
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    Ok(HarvestedRef { ref_name: namespace.to_owned(), target, object_count })
}

fn canonical_session_root(
    directory: &Path,
    common_dir: &Path,
    workdir: Option<&Path>,
) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(directory)
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
    }
    let root = directory
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    let common = common_dir
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    if root.starts_with(&common) || common.starts_with(&root) {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
    }
    if let Some(workdir) = workdir {
        let checkout = workdir
            .canonicalize()
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
        if root.starts_with(&checkout) || checkout.starts_with(&root) {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
        }
    }
    Ok(root)
}

fn copy_graph(
    source: &Repository,
    destination: &Repository,
    root: Oid,
    stage: MicroVmStage,
) -> Result<usize> {
    let source_odb = source.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let destination_odb =
        destination.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let mut pending = vec![root];
    let mut visited = HashSet::new();
    while let Some(oid) = pending.pop() {
        if !visited.insert(oid) {
            continue;
        }
        let data =
            source_odb.read(oid).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
        let written = destination_odb
            .write(data.kind(), data.data())
            .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
        if written != oid {
            return Err(refused(stage, MicroVmRefusal::HarvestRefused));
        }
        let object = destination
            .find_object(oid, None)
            .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
        match data.kind() {
            ObjectType::Commit => {
                let commit = object
                    .as_commit()
                    .ok_or_else(|| refused(stage, MicroVmRefusal::HarvestRefused))?;
                pending.push(commit.tree_id());
                pending.extend(commit.parent_ids());
            }
            ObjectType::Tree => {
                let tree = object
                    .as_tree()
                    .ok_or_else(|| refused(stage, MicroVmRefusal::HarvestRefused))?;
                pending.extend(
                    tree.iter()
                        .filter(|entry| entry.filemode() != GITLINK_FILEMODE)
                        .map(|entry| entry.id()),
                );
            }
            ObjectType::Tag => {
                let tag = object
                    .as_tag()
                    .ok_or_else(|| refused(stage, MicroVmRefusal::HarvestRefused))?;
                pending.push(tag.target_id());
            }
            ObjectType::Blob => {}
            _ => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
        }
    }
    Ok(visited.len())
}

fn inspect_guest_tree(root: &Path) -> Result<()> {
    let mut pending = vec![root.to_path_buf()];
    let mut seen = 1usize;
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        if metadata.file_type().is_symlink() || (!metadata.is_file() && !metadata.is_dir()) {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
        }
        #[cfg(unix)]
        if metadata.is_file() && metadata.nlink() != 1 {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
        }
        if metadata.is_dir() {
            let entries = fs::read_dir(&path)
                .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
            for entry in entries {
                let entry = entry.map_err(|_| {
                    refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)
                })?;
                seen = seen.checked_add(1).filter(|count| *count <= MAX_GUEST_ENTRIES).ok_or_else(
                    || refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused),
                )?;
                pending.push(entry.path());
            }
        }
    }
    Ok(())
}

fn neutralize_guest_gitdir(guest_gitdir: &Path, snapshot_objects: &Path) -> Result<()> {
    let alternate_path = guest_gitdir.join(ALTERNATES_FILE);
    let size = fs::metadata(&alternate_path)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?
        .len();
    if size > MAX_ALTERNATE_BYTES {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    let expected = snapshot_objects
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    replace_guest_file(&alternate_path, format!("{}\n", expected.display()).as_bytes())?;
    replace_guest_file(&guest_gitdir.join(CONFIG_FILE), NEUTRAL_CONFIG.as_bytes())?;
    Ok(())
}

fn reject_guest_repository_redirects(guest_gitdir: &Path) -> Result<()> {
    for file in [COMMONDIR_FILE, GITDIR_FILE] {
        match fs::symlink_metadata(guest_gitdir.join(file)) {
            Ok(_) => return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)),
        }
    }
    Ok(())
}

fn replace_guest_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    temporary
        .write_all(bytes)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    temporary
        .persist(path)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    sync_directory(parent)
}

fn neutralize(repo: &Repository) -> Result<()> {
    let config = Config::new()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    repo.set_config(&config)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))
}

fn refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}
