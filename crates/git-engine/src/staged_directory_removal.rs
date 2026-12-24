#[cfg(unix)]
pub use quarantine::reconcile_staged_directory_quarantine;
#[cfg(unix)]
use quarantine::{directory_is_empty, remove_empty_quarantine, token_only_quarantine};
#[cfg(unix)]
use recorded::snapshot_parent_if_present;
#[cfg(unix)]
pub use recorded::{reconcile_pending_quarantine, reconcile_snapshot_quarantine};
#[cfg(unix)]
pub(crate) use recorded::{
    reconcile_recorded_snapshot_quarantine, recorded_token_only_quarantine_is_verifiable,
    remove_recorded_snapshot_directory, remove_staged_checkout,
};
#[cfg(not(unix))]
pub use removal::remove_staged_directory_without_checkout;
#[cfg(unix)]
pub use removal::{
    GuestStageEntryError, remove_staged_directory_tree_no_follow,
    remove_staged_directory_without_checkout, remove_staged_directory_without_checkout_recorded,
};
pub use removal::{remove_staged_directory_until_done, remove_staged_directory_with};
use snapshot::validate_snapshot_relative;
#[cfg(unix)]
pub use snapshot::{record_staged_checkout_snapshot, remove_snapshot_directory_bound_all_recorded};
#[cfg(unix)]
use snapshot::{
    restore_owner_access, restore_snapshot_entry, snapshot_stat, stat_identity,
    validate_snapshot_kind,
};

mod quarantine;
mod recorded;
mod removal;
mod snapshot;

use std::io;
#[cfg(unix)]
use std::io::Read;
use std::path::Path;
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, Stat, fchmod, fstat, mkdirat, open, openat, renameat,
    statat, unlinkat,
};
#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

pub const MAX_STAGED_DELETE_ATTEMPTS: usize = 64;
#[cfg(unix)]
const CURRENT_DIRECTORY_ENTRY: &[u8] = b".";
#[cfg(unix)]
const PARENT_DIRECTORY_ENTRY: &[u8] = b"..";
pub const STAGED_DELETE_QUARANTINE_PREFIX: &str = "gitvane-staged-prune-";
pub const PENDING_QUARANTINE_IDENTITY: (u64, u64) = (0, 0);
#[cfg(unix)]
const QUARANTINE_NONCE_BYTES: usize = 16;
pub(crate) const FINDER_FILE: &str = ".DS_Store";
#[cfg(unix)]
const QUARANTINE_STAGE_TOKEN_FILE: &str = "stage-token";
pub const QUARANTINE_CLEANUP_PREFIX: &str = "gitvane-quarantine-cleanup-";
#[cfg(unix)]
const MOUNTED_VOLUME: &str = "another volume is mounted inside the worktree";
#[cfg(unix)]
const STAGED_DIRECTORY_CHANGED: &str = "staged directory changed during removal";
#[cfg(unix)]
pub(crate) const SNAPSHOT_ROOT_QUARANTINE_NAME: &str = "root";
#[cfg(unix)]
pub(crate) const MAX_STAGED_TREE_DEPTH: usize = 128;
#[cfg(unix)]
fn exceeds_staged_depth(relative: &Path) -> bool {
    relative.components().count() >= MAX_STAGED_TREE_DEPTH
}

pub(crate) fn path_at_staged_depth_cap(checkout: &Path) -> io::Result<Option<std::path::PathBuf>> {
    #[cfg(unix)]
    let device = std::os::unix::fs::MetadataExt::dev(&std::fs::symlink_metadata(checkout)?);
    let mut pending = vec![std::path::PathBuf::new()];
    while let Some(prefix) = pending.pop() {
        for entry in std::fs::read_dir(checkout.join(&prefix))? {
            let entry = entry?;
            let relative = prefix.join(entry.file_name());
            if exceeds_staged_depth(&relative) {
                return Ok(Some(checkout.join(relative)));
            }
            if entry.file_type()?.is_dir() {
                #[cfg(unix)]
                if std::os::unix::fs::MetadataExt::dev(&entry.metadata()?) != device {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{MOUNTED_VOLUME}: {}", entry.path().display()),
                    ));
                }
                pending.push(relative);
            }
        }
    }
    Ok(None)
}

fn reserve_quarantine_path(parent: &Path) -> io::Result<std::path::PathBuf> {
    let mut nonce = [0u8; QUARANTINE_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
    let suffix = nonce.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    Ok(parent.join(format!("{STAGED_DELETE_QUARANTINE_PREFIX}{suffix}")))
}

#[cfg(unix)]
fn create_reserved_quarantine(parent: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    mkdirat(parent, name, Mode::RWXU).map_err(io::Error::from)?;
    let directory = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let created = fstat(&directory).map_err(io::Error::from)?;
    let bound = snapshot_stat(parent, name)?;
    if stat_identity(&created)? != stat_identity(&bound)? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    std::fs::File::from(
        openat(parent, ".", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
            .map_err(io::Error::from)?,
    )
    .sync_all()?;
    Ok(directory)
}

#[derive(Clone)]
pub struct StagedQuarantineIdentity {
    pub staged: (u64, u64),
    pub quarantine: (u64, u64),
    pub stage_token: Option<(u64, u64)>,
    pub sidecar: Option<(u64, u64)>,
    pub holder: Option<StagedQuarantineHolder>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct StagedQuarantineHolder {
    pub path: std::path::PathBuf,
    pub identity: (u64, u64),
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum SnapshotKind {
    Directory,
    File,
    Symlink,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SnapshotEntry {
    pub relative: std::path::PathBuf,
    pub kind: SnapshotKind,
    metadata: Option<SnapshotMetadata>,
    #[cfg(unix)]
    root_identity: Option<(u64, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SnapshotMetadata {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    size: i128,
    modified_seconds: i128,
    modified_nanoseconds: i128,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VerifiedCheckout {
    entries: Vec<SnapshotEntry>,
    discardable: std::collections::BTreeSet<std::path::PathBuf>,
}

#[cfg(unix)]
pub enum QuarantineReconciliation {
    Staged,
    Removed,
    Unrecovered,
}
