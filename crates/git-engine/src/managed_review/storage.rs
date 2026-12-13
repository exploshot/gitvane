use super::*;
use std::time::SystemTime;

const ACTIVITY_LEASE_FILE: &str = "gitvane-analysis-lease";
const LAST_ANALYSIS_FILE: &str = "gitvane-last-analysis";
const MAX_ROOT_ENTRIES: usize = MAX_SANDBOX_REPOSITORIES * MAX_LOCATOR_DEPTH;

struct Candidate {
    host: OwnedFd,
    directory: OwnedFd,
    lock: Lock,
    _activity: Lock,
    path: PathBuf,
    name: String,
    bytes: u64,
    analyzed: Option<SystemTime>,
}

fn names(directory: &OwnedFd) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(directory).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") || entry.file_type() == FileType::RegularFile {
            continue;
        }
        if names.len() >= MAX_ROOT_ENTRIES {
            return Err(budget(Budget::TreeEntries));
        }
        names.push(name.to_str().map_err(|_| refused(Rejection::UnsafeDirectory))?.to_owned());
    }
    Ok(names)
}

pub(super) fn contained(root: &ManagedReviewRoot, path: &Path, directory: &OwnedFd) -> Result<()> {
    verify_binding(&root.path, &root.directory)?;
    let canonical_root = root.path.canonicalize().map_err(storage)?;
    let canonical = path.canonicalize().map_err(storage)?;
    if canonical_root != root.path
        || canonical != path
        || !canonical.starts_with(&canonical_root)
        || canonical == canonical_root
    {
        return Err(refused(Rejection::UnsafeDirectory));
    }
    verify_binding(path, directory)
}

fn activity_file(directory: &OwnedFd) -> Result<OwnedFd> {
    let fd = openat(
        directory,
        ACTIVITY_LEASE_FILE,
        OFlags::CREATE | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        FILE_MODE,
    )
    .map_err(storage)?;
    require_owned_empty_single_link_file(&fd)?;
    Ok(fd)
}

fn require_owned_empty_single_link_file(fd: &OwnedFd) -> Result<()> {
    let info = record_stat(|| fstat(fd)).map_err(storage)?;
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || info.st_nlink != 1
        || info.st_size != 0
        || info.st_uid != rustix::process::geteuid().as_raw()
    {
        return Err(refused(Rejection::UnsafeDirectory));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/managed_review_storage.rs"]
mod tests;

pub(super) fn activity_lease(directory: &OwnedFd) -> Result<Lock> {
    let fd = activity_file(directory)?;
    flock(&fd, FlockOperation::NonBlockingLockShared).map_err(storage)?;
    Ok(Lock(fd))
}

fn eviction_lease(directory: &OwnedFd) -> Result<Option<Lock>> {
    let fd = activity_file(directory)?;
    match flock(&fd, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(Lock(fd))),
        Err(Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(storage(error)),
    }
}

fn last_analysis(directory: &OwnedFd) -> Result<Option<SystemTime>> {
    let fd = match openat(directory, LAST_ANALYSIS_FILE, FILE_FLAGS, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(refused(Rejection::UnsafeDirectory)),
    };
    let file = File::from(fd);
    let metadata = record_stat(|| file.metadata()).map_err(storage)?;
    if !metadata.is_file() || metadata.len() != 0 {
        return Err(refused(Rejection::UnsafeDirectory));
    }
    Ok(Some(metadata.modified().map_err(storage)?))
}

pub(super) fn mark_analysis(path: &Path, directory: &OwnedFd) -> Result<()> {
    usage_cache::invalidate(path)?;
    let fd = openat(
        directory,
        LAST_ANALYSIS_FILE,
        OFlags::WRONLY.union(OFlags::CREATE).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC),
        FILE_MODE,
    )
    .map_err(storage)?;
    require_owned_empty_single_link_file(&fd)?;
    File::from(fd).set_modified(SystemTime::now()).map_err(storage)
}

pub(super) fn remove(root: &ManagedReviewRoot, key: &ManagedReviewKey) -> Result<bool> {
    let _root_lock = Lock::acquire(&root.directory, &ManagedReviewControl::new())?;
    verify_binding(&root.path, &root.directory)?;
    let host = match child_directory(&root.directory, key.host(), false) {
        Ok(host) => host,
        Err(Error::ReviewRepository { reason: Rejection::MissingCommit }) => return Ok(false),
        Err(error) => return Err(error),
    };
    if !exists(&host, key.remote_id())? {
        return Ok(false);
    }
    let directory = child_directory(&host, key.remote_id(), false)?;
    let path = root.path.join(key.host()).join(key.remote_id());
    contained(root, &path, &directory)?;
    let lock =
        Lock::try_acquire(&directory)?.ok_or_else(|| refused(Rejection::StorageUnavailable))?;
    let _activity =
        eviction_lease(&directory)?.ok_or_else(|| refused(Rejection::StorageUnavailable))?;
    verify_binding(&path, lock.descriptor())?;
    cleanup_stage(root, &host, key.host(), &format!("{}{STAGING_SUFFIX}", key.remote_id()))?;
    usage_cache::invalidate(&path)?;
    let mut removed = DiskUsage { bytes: 0, entries: 0 };
    scan(&directory, 0, &mut removed, true)?;
    unlinkat(&host, key.remote_id(), AtFlags::REMOVEDIR).map_err(storage)?;
    Ok(true)
}

pub(super) fn reserve(
    root: &ManagedReviewRoot,
    target: &ManagedReviewKey,
    protected: &BTreeSet<ManagedReviewKey>,
    quota_bytes: u64,
) -> Result<()> {
    let share = quota_bytes / MAX_ACTIVE_PREPARATIONS as u64;
    let mut charged = share;
    let mut repositories = 1;
    let mut preparations = 1;
    let mut candidates = Vec::new();
    let mut unpinned_fixed_bytes = 0u64;
    let mut unpinned_fixed_count = 0usize;
    for hostname in names(&root.directory)? {
        validate_host(&hostname)?;
        let host = child_directory(&root.directory, &hostname, false)?;
        let host_path = root.path.join(&hostname);
        contained(root, &host_path, &host)?;
        let entries = names(&host)?;
        if entries.is_empty() && hostname != target.host() {
            contained(root, &host_path, &host)?;
            unlinkat(&root.directory, hostname.as_str(), AtFlags::REMOVEDIR).map_err(storage)?;
            continue;
        }
        for name in &entries {
            if let Some(repository) = name.strip_suffix(STAGING_SUFFIX) {
                ManagedReviewKey::parse(&hostname, repository)?;
                let stage = child_directory(&host, name, false)?;
                contained(root, &host_path.join(name), &stage)?;
                if !exists(&host, repository)? {
                    return Err(refused(Rejection::UnsafeDirectory));
                }
            }
        }
        for name in entries {
            if name.ends_with(STAGING_SUFFIX) {
                continue;
            }
            let key = ManagedReviewKey::parse(&hostname, &name)?;
            let directory = child_directory(&host, &name, false)?;
            let path = host_path.join(&name);
            contained(root, &path, &directory)?;
            if key == *target {
                charged = charged
                    .checked_add(usage(&directory)?.bytes)
                    .ok_or_else(|| budget(Budget::DiskBytes))?;
                continue;
            }
            repositories += 1;
            if repositories > MAX_ROOT_ENTRIES {
                return Err(budget(Budget::RepositoryCount));
            }
            let Some(lock) = Lock::try_acquire(&directory)? else {
                let preparing = exists(&host, &format!("{name}{STAGING_SUFFIX}"))?;
                if preparing {
                    preparations += 1;
                }
                let reservation = match usage_cache::recorded_bytes(&path)? {
                    Some(recorded) if preparing => recorded.max(share),
                    Some(recorded) => recorded,
                    None => share,
                };
                charged =
                    charged.checked_add(reservation).ok_or_else(|| budget(Budget::DiskBytes))?;
                if !protected.contains(&key) {
                    unpinned_fixed_bytes += reservation;
                    unpinned_fixed_count += 1;
                }
                continue;
            };
            cleanup_stage(root, &host, &hostname, &format!("{name}{STAGING_SUFFIX}"))?;
            let measured = usage(&directory)?;
            charged =
                charged.checked_add(measured.bytes).ok_or_else(|| budget(Budget::DiskBytes))?;
            if protected.contains(&key) {
                continue;
            }
            let Some(activity) = eviction_lease(&directory)? else {
                unpinned_fixed_bytes += measured.bytes;
                unpinned_fixed_count += 1;
                continue;
            };
            let analyzed = last_analysis(&directory)?;
            candidates.push(Candidate {
                host: openat(&host, ".", DIRECTORY_FLAGS, Mode::empty()).map_err(storage)?,
                directory,
                lock,
                _activity: activity,
                path,
                name,
                bytes: measured.bytes,
                analyzed,
            });
        }
    }
    if preparations > MAX_ACTIVE_PREPARATIONS {
        return Err(budget(Budget::ConcurrentPreparations));
    }
    candidates.sort_by(|left, right| {
        left.analyzed.cmp(&right.analyzed).then_with(|| left.path.cmp(&right.path))
    });
    let mut evictions = Vec::new();
    for candidate in candidates {
        if charged <= quota_bytes
            && repositories <= MAX_SANDBOX_REPOSITORIES
            && candidate.bytes <= quota_bytes
        {
            continue;
        }
        charged = charged.checked_sub(candidate.bytes).ok_or_else(|| budget(Budget::DiskBytes))?;
        repositories -= 1;
        evictions.push(candidate);
    }
    if charged.saturating_sub(unpinned_fixed_bytes) > quota_bytes
        || repositories.saturating_sub(unpinned_fixed_count) > MAX_SANDBOX_REPOSITORIES
    {
        return Err(refused(Rejection::PinnedQuotaExceeded));
    }
    if charged > quota_bytes {
        return Err(budget(Budget::DiskBytes));
    }
    if repositories > MAX_SANDBOX_REPOSITORIES {
        return Err(budget(Budget::RepositoryCount));
    }
    for candidate in evictions {
        contained(root, &candidate.path, &candidate.directory)?;
        verify_binding(&candidate.path, candidate.lock.descriptor())?;
        usage_cache::invalidate(&candidate.path)?;
        let mut measured = DiskUsage { bytes: 0, entries: 0 };
        scan(&candidate.directory, 0, &mut measured, true)?;
        unlinkat(&candidate.host, candidate.name.as_str(), AtFlags::REMOVEDIR).map_err(storage)?;
    }
    Ok(())
}
