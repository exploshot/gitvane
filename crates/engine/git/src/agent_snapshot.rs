use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use git2::{Index, Indexer, ObjectType, Odb, Oid, Repository, RepositoryInitOptions};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, MicroVmRefusal, MicroVmStage, Result};

use crate::CloneCancelHandle;
use crate::own_commits::carry_created_commits;
use crate::purge_repack::{recorded_parents, settle_pack};
use crate::repository::{open_admitted_linked_worktree, open_admitted_linked_worktree_for_write};
use crate::status::is_plain_index;

pub const MICROVM_WORKTREE_GIT_DIRECTORY: &str = ".gitvane-guest-git";
const MICROVM_WORKTREE_PATH: &str = "/worktree";
const MICROVM_WORKTREE_GIT_FILE: &str = ".git";
pub const MICROVM_MOUNT_NONCE_FILE: &str = ".gitvane-mount-nonce";
const MICROVM_WORKTREE_EXCLUDE: &str =
    ".gitvane-guest-git/\n.gitvane-mount-nonce\n/.gitvane-conflict-bundle-*.json\n";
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
const STAGE_BASELINE_OPERATION: &str = "read_stage_index_baseline";
const STAGE_DISCARD_MARKER: &str = "gitvane-microvm-stage-discard";
pub(crate) const STAGE_PENDING_PREFIX: &str = ".gitvane-microvm-stage-";
const STAGE_PENDING_MARKER: &str = "gitvane-stage-pending";
const STAGE_PENDING_BYTES: &[u8] = b"pending\n";
const COMMONDIR_FILE: &str = "commondir";
const GITDIR_FILE: &str = "gitdir";
const HOOKS_DIRECTORY: &str = "hooks";
const NEUTRAL_CONFIG: &str =
    "[core]\n\trepositoryformatversion = 0\n\tbare = true\n[pack]\n\twindow = 0\n";
const OBJECTS_DIRECTORY: &str = "objects";
const PACK_DIRECTORY: &str = "objects/pack";
const PACK_MODE: u32 = 0o444;
const SHALLOW_FILE: &str = "shallow";
const GUEST_HISTORY_DEPTH: usize = 200;
pub(crate) const GUEST_AGENT_EMAIL: &str = "gitvane-agent@localhost";
const UNCARRIED_COMMITS: &str = "the commits of a sandboxed run could not be noted";
macro_rules! agent_author_name {
    () => {
        "GitVane Agent"
    };
}
macro_rules! agent_author_email {
    () => {
        "gitvane-agent@localhost"
    };
}
pub(crate) const AGENT_AUTHOR_NAME: &str = agent_author_name!();
pub(crate) const AGENT_AUTHOR_EMAIL: &str = agent_author_email!();
const MICROVM_WORKTREE_CONFIG: &str = concat!(
    "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = /worktree\n",
    "[gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n[user]\n\tname = ",
    agent_author_name!(),
    "\n\temail = ",
    agent_author_email!(),
    "\n"
);
const STAGE_WORKTREE_OPERATION: &str = "stage_microvm_worktree_gitdir";
const RECONCILE_WORKTREE_OPERATION: &str = "reconcile_microvm_worktree_gitdir";
const GITLINK_FILEMODE: i32 = 0o160000;
const INDEX_STAGE_MASK: u16 = 0x3000;
const MAX_GUEST_ENTRIES: usize = 1_000_000;

enum PendingMarker {
    Missing,
    Incomplete,
    Complete,
}

pub fn stage_microvm_worktree_gitdir(
    worktree: &Path,
    cancel: &CloneCancelHandle,
) -> Result<PathBuf> {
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
    copy_recent_history(&source, &guest, head.id(), cancel)?;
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

pub(crate) fn is_staged_for_agent(repo: &Repository) -> Result<bool> {
    let baseline = repo.path().join(STAGE_INDEX_BASELINE);
    match fs::symlink_metadata(&baseline) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::Repo {
            operation: STAGE_BASELINE_OPERATION,
            path: Some(baseline),
            detail: error.to_string(),
        }),
    }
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

fn require_plain_guest_index(
    host: &Repository,
    directory: &Path,
    stage: MicroVmStage,
) -> Result<()> {
    match is_plain_index(&directory.join(INDEX_FILE), host.object_format()) {
        Ok(true) => Ok(()),
        _ => Err(refused(stage, MicroVmRefusal::HarvestRefused)),
    }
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
    require_plain_guest_index(source, directory, MicroVmStage::Artifact).map_err(|_| invalid())?;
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
        require_plain_guest_index(&host, &directory, MicroVmStage::Reconcile)?;
        copy_new_history(&guest, &host, guest_head.id(), &host_head)?;
        let mut imported_index = prepare_index(&guest, &host, MicroVmStage::Reconcile)?;
        host.set_head_detached(guest_head.id())
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        if let Err(error) = carry_created_commits(&guest, &host, guest_head.id()) {
            tracing::warn!(%error, "{UNCARRIED_COMMITS}");
        }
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
    let objects = destination.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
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
            let (_, kind) = objects
                .read_header(entry.id)
                .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
            if kind != ObjectType::Blob {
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

fn copy_recent_history(
    source: &Repository,
    guest: &Repository,
    head: Oid,
    cancel: &CloneCancelHandle,
) -> Result<()> {
    let stage = MicroVmStage::Artifact;
    let failed = |_: git2::Error| refused(stage, MicroVmRefusal::HarvestRefused);
    let host_objects =
        Odb::open_ext(&source.commondir().join(OBJECTS_DIRECTORY), source.object_format())
            .map_err(failed)?;
    let reader = Repository::open_bare(guest.path()).map_err(failed)?;
    reader.set_odb(&host_objects).map_err(failed)?;
    let mut selection = Selection::new(&reader, cancel, stage);
    let shallow = source.is_shallow();
    let cut = selection.add_commits(head, GUEST_HISTORY_DEPTH, &|commit| {
        Ok(shallow && !host_objects.exists(commit))
    })?;
    selection.add_index(&source.index().map_err(failed)?);
    selection.write_pack(guest)?;
    let boundary: BTreeSet<String> = cut.iter().map(|(commit, _)| format!("{commit}\n")).collect();
    if boundary.is_empty() {
        return Ok(());
    }
    fs::write(guest.path().join(SHALLOW_FILE), boundary.into_iter().collect::<String>())
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))
}

fn copy_new_history(
    guest: &Repository,
    host: &Repository,
    head: Oid,
    base: &git2::Commit<'_>,
) -> Result<()> {
    let stage = MicroVmStage::Reconcile;
    let failed = |_: git2::Error| refused(stage, MicroVmRefusal::HarvestRefused);
    let cancel = CloneCancelHandle::new();
    let host_objects = host.odb().map_err(failed)?;
    let mut held = Selection::new(host, &cancel, stage);
    held.add_trees(vec![base.tree_id()])?;
    let mut selection = Selection::new(guest, &cancel, stage);
    selection.visited = held.visited;
    let links = selection.add_commits(head, usize::MAX, &|commit| {
        Ok(commit == base.id()
            || host_objects.exists(commit)
                && host.graph_descendant_of(base.id(), commit).map_err(failed)?)
    })?;
    if head != base.id() && !links.iter().any(|(_, parent)| *parent == base.id()) {
        return Err(refused(stage, MicroVmRefusal::HarvestRefused));
    }
    selection.add_index(&guest.index().map_err(failed)?);
    selection.write_pack(host)
}

struct Selection<'a> {
    source: &'a Repository,
    cancel: &'a CloneCancelHandle,
    stage: MicroVmStage,
    visited: HashSet<Oid>,
    objects: Vec<Oid>,
}

impl<'a> Selection<'a> {
    fn new(source: &'a Repository, cancel: &'a CloneCancelHandle, stage: MicroVmStage) -> Self {
        Self { source, cancel, stage, visited: HashSet::new(), objects: Vec::new() }
    }

    fn failed<E>(&self) -> impl Fn(E) -> Error + use<E> {
        let stage = self.stage;
        move |_| refused(stage, MicroVmRefusal::HarvestRefused)
    }

    fn checkpoint(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Cancelled });
        }
        Ok(())
    }

    fn add(&mut self, oid: Oid) -> bool {
        let is_new = self.visited.insert(oid);
        if is_new {
            self.objects.push(oid);
        }
        is_new
    }

    fn add_commits(
        &mut self,
        head: Oid,
        depth: usize,
        is_held: &dyn Fn(Oid) -> Result<bool>,
    ) -> Result<Vec<(Oid, Oid)>> {
        let mut links = Vec::new();
        let mut trees = Vec::new();
        let mut level = vec![head];
        for _ in 0..depth {
            let mut parents = Vec::new();
            for oid in level {
                if self.visited.contains(&oid) || is_held(oid)? {
                    continue;
                }
                self.add(oid);
                trees.push(self.source.find_commit(oid).map_err(self.failed())?.tree_id());
                for parent in recorded_parents(self.source, oid).map_err(self.failed())? {
                    links.push((oid, parent));
                    parents.push(parent);
                }
            }
            if parents.is_empty() {
                break;
            }
            level = parents;
        }
        links.retain(|(_, parent)| !self.visited.contains(parent));
        self.add_trees(trees)?;
        Ok(links)
    }

    fn add_trees(&mut self, mut pending: Vec<Oid>) -> Result<()> {
        let objects = self.source.odb().map_err(self.failed())?;
        while let Some(oid) = pending.pop() {
            self.checkpoint()?;
            if !self.add(oid) {
                continue;
            }
            for entry in self.source.find_tree(oid).map_err(self.failed())?.iter() {
                let id = entry.id();
                let is_expected = match entry.kind() {
                    Some(ObjectType::Tree) => {
                        pending.push(id);
                        true
                    }
                    Some(ObjectType::Blob) => {
                        !self.add(id)
                            || objects.read_header(id).map_err(self.failed())?.1 == ObjectType::Blob
                    }
                    kind => kind == Some(ObjectType::Commit),
                };
                if !is_expected {
                    return Err(refused(self.stage, MicroVmRefusal::HarvestRefused));
                }
            }
        }
        Ok(())
    }

    fn add_index(&mut self, index: &Index) {
        for entry in index.iter().filter(|entry| entry.mode != GITLINK_FILEMODE as u32) {
            self.add(entry.id);
        }
    }

    fn write_pack(&self, destination: &Repository) -> Result<()> {
        if self.objects.is_empty() {
            return Ok(());
        }
        let mut pack = self.source.packbuilder().map_err(self.failed())?;
        for oid in &self.objects {
            self.checkpoint()?;
            pack.insert_object(*oid, None).map_err(self.failed())?;
        }
        let directory = destination.commondir().join(PACK_DIRECTORY);
        fs::create_dir_all(&directory).map_err(self.failed())?;
        let format = destination.object_format();
        let mut indexer =
            Indexer::new_ext(None, &directory, PACK_MODE, false, format).map_err(self.failed())?;
        let written =
            pack.foreach(|bytes| !self.cancel.is_cancelled() && indexer.write_all(bytes).is_ok());
        self.checkpoint()?;
        written.map_err(self.failed())?;
        let name = indexer.commit().map_err(self.failed())?;
        settle_pack(destination, &directory.join(format!("pack-{name}"))).map_err(self.failed())
    }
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

fn refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}
