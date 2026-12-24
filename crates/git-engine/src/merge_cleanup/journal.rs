use super::*;

pub(super) fn cleanup_git_error(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

pub(super) fn cleanup_operation_active() -> Error {
    Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() }
}

pub(crate) fn invalid_cleanup(path: &Path, check: CleanupCheck) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        Error::MergeCleanupValidation { path: path.to_path_buf(), check },
    )
}

#[cfg(unix)]
pub(crate) fn staged_tree_depth_path(error: &io::Error) -> Option<&Path> {
    match error.get_ref().and_then(|inner| inner.downcast_ref::<Error>()) {
        Some(Error::MergeCleanupValidation { path, check })
            if *check == CleanupCheck::StagedTreeDepth =>
        {
            Some(path)
        }
        _ => None,
    }
}

#[cfg(unix)]
pub(crate) fn is_staged_tree_depth_error(error: &io::Error) -> bool {
    staged_tree_depth_path(error).is_some()
}

#[cfg(unix)]
pub(super) fn cleanup_step(path: &Path, check: CleanupCheck, source: io::Error) -> io::Error {
    io::Error::new(
        source.kind(),
        Error::MergeCleanupRecovery { path: path.to_path_buf(), check, source: source.into() },
    )
}

#[cfg(unix)]
pub(super) fn restore_checkout_head(record: &MergeCleanupQuarantineRecord) -> io::Result<()> {
    let linked = open_repository_path(&record.checkout).map_err(|error| {
        cleanup_step(&record.checkout, CleanupCheck::RepositoryOpen, io::Error::other(error))
    })?;
    linked.set_head(&record.branch_ref).map_err(|error| {
        cleanup_step(&record.checkout, CleanupCheck::HeadRestore, io::Error::other(error))
    })?;
    Ok(())
}

#[cfg(unix)]
pub(super) fn sync_cleanup_directory(path: &Path) -> io::Result<()> {
    let directory = std::fs::File::open(path)
        .map_err(|error| cleanup_step(path, CleanupCheck::DirectoryOpen, error))?;
    directory.sync_all().map_err(|error| cleanup_step(path, CleanupCheck::DirectorySync, error))
}

#[cfg(unix)]
pub(super) fn rename_cleanup_checkout(source: &Path, target: &Path) -> io::Result<()> {
    clear_finder_metadata_destination(target)?;
    std::fs::rename(source, target).map_err(|error| {
        cleanup_step(
            target,
            CleanupCheck::CheckoutRestore,
            cleanup_step(source, CleanupCheck::CheckoutRestore, error),
        )
    })
}

#[cfg(unix)]
pub(super) fn validate_cleanup(valid: bool, path: &Path, check: CleanupCheck) -> io::Result<()> {
    if valid { Ok(()) } else { Err(invalid_cleanup(path, check)) }
}

#[cfg(unix)]
fn read_merge_cleanup_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    let bytes = read_merge_cleanup_bytes(path, MAX_QUARANTINE_RECORD_BYTES)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| cleanup_step(path, CleanupCheck::JsonDecode, io::Error::other(error)))
}

#[cfg(unix)]
pub(super) fn read_merge_cleanup_bytes(path: &Path, bound: u64) -> io::Result<Vec<u8>> {
    let descriptor = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|error| cleanup_step(path, CleanupCheck::RecordOpen, io::Error::from(error)))?;
    let file = std::fs::File::from(descriptor);
    validate_cleanup(
        file.metadata()
            .map_err(|error| cleanup_step(path, CleanupCheck::Metadata, error))?
            .is_file(),
        path,
        CleanupCheck::RegularFile,
    )?;
    let mut bytes = Vec::new();
    file.take(bound + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| cleanup_step(path, CleanupCheck::RecordRead, error))?;
    validate_cleanup(bytes.len() as u64 <= bound, path, CleanupCheck::RecordBound)?;
    Ok(bytes)
}

#[cfg(unix)]
pub(super) fn merge_cleanup_identity(repo: &Repository) -> io::Result<PathBuf> {
    repo.commondir()
        .canonicalize()
        .map_err(|error| cleanup_step(repo.commondir(), CleanupCheck::Canonicalize, error))
}

#[cfg(unix)]
pub(super) fn merge_cleanup_staging_root(repo: &Repository, parent: &Path) -> io::Result<PathBuf> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;

    let parent = parent
        .canonicalize()
        .map_err(|error| cleanup_step(parent, CleanupCheck::Canonicalize, error))?;
    let identity = merge_cleanup_identity(repo)?;
    let digest = Sha256::digest(identity.as_os_str().as_bytes());
    Ok(parent.join(format!("{STAGING_ROOT_PREFIX}{digest:x}")))
}

#[cfg(unix)]
pub(super) fn create_merge_cleanup_staging_root(root: &Path) -> io::Result<()> {
    match std::fs::create_dir(root) {
        Ok(()) => {
            let parent =
                root.parent().ok_or_else(|| invalid_cleanup(root, CleanupCheck::Parent))?;
            sync_cleanup_directory(parent)?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(cleanup_step(root, CleanupCheck::DirectoryCreate, error)),
    }
    validate_cleanup(
        std::fs::symlink_metadata(root)
            .map_err(|error| cleanup_step(root, CleanupCheck::Metadata, error))?
            .is_dir(),
        root,
        CleanupCheck::Directory,
    )?;
    Ok(())
}

#[cfg(unix)]
pub fn merge_cleanup_journal_path(staging: &Path) -> io::Result<PathBuf> {
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let name = staging.file_name().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Name))?;
    let mut journal_name = name.to_os_string();
    journal_name.push(JOURNAL_SUFFIX);
    Ok(root.join(journal_name))
}

#[cfg(unix)]
pub(super) fn merge_cleanup_pointer_path(common: &Path, staging: &Path) -> io::Result<PathBuf> {
    merge_cleanup_owner_path(common, staging, JOURNAL_POINTER_PREFIX)
}

#[cfg(unix)]
pub(super) fn merge_cleanup_intent_path(common: &Path, staging: &Path) -> io::Result<PathBuf> {
    merge_cleanup_owner_path(common, staging, STAGING_INTENT_PREFIX)
}

#[cfg(unix)]
fn merge_cleanup_owner_path(common: &Path, staging: &Path, prefix: &str) -> io::Result<PathBuf> {
    let name = staging.file_name().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Name))?;
    validate_cleanup(
        name.as_encoded_bytes().starts_with(STAGING_PREFIX.as_bytes()),
        staging,
        CleanupCheck::StagingPrefix,
    )?;
    let mut name_with_prefix = std::ffi::OsString::from(prefix);
    name_with_prefix.push(name);
    name_with_prefix.push(JOURNAL_SUFFIX);
    Ok(common.join(name_with_prefix))
}

#[cfg(unix)]
pub(super) fn write_merge_cleanup_intent(intent: &MergeCleanupStagingIntent) -> io::Result<()> {
    let path = merge_cleanup_intent_path(&intent.repository_identity, &intent.staging)?;
    let bytes = serde_json::to_vec(intent)
        .map_err(|error| cleanup_step(&path, CleanupCheck::JsonEncode, io::Error::other(error)))?;
    crate::atomic_write::publish(&path, &bytes, true)
        .map_err(|error| cleanup_step(&path, CleanupCheck::RecordPublish, error))
}

#[cfg(unix)]
pub(super) fn read_merge_cleanup_intent(path: &Path) -> io::Result<MergeCleanupStagingIntent> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
pub(super) fn remove_merge_cleanup_intent(common: &Path, staging: &Path) -> io::Result<()> {
    let path = merge_cleanup_intent_path(common, staging)?;
    if merge_cleanup_metadata(&path)?.is_none() {
        return Ok(());
    }
    let intent = read_merge_cleanup_intent(&path)?;
    validate_cleanup(intent.version == QUARANTINE_RECORD_VERSION, &path, CleanupCheck::Version)?;
    validate_cleanup(
        intent.repository_identity.as_path() == common,
        &path,
        CleanupCheck::Repository,
    )?;
    validate_cleanup(intent.staging.as_path() == staging, &path, CleanupCheck::Staging)?;
    std::fs::remove_file(&path)
        .map_err(|error| cleanup_step(&path, CleanupCheck::FileRemoval, error))?;
    sync_cleanup_directory(common)
}

pub(super) fn unrecorded_entry_requires_attention(
    name: &std::ffi::OsStr,
    regular: bool,
    metadata_only: bool,
) -> bool {
    if regular && name == FINDER_FILE {
        return false;
    }
    !metadata_only
        || name == FINDER_FILE
        || name.as_encoded_bytes().starts_with(APPLEDOUBLE_PREFIX.as_bytes())
}

fn finder_metadata_only_tree(directory: &Path) -> io::Result<bool> {
    let mut finder_only = true;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if unrecorded_entry_requires_attention(&entry.file_name(), kind.is_file(), true) {
            return Err(invalid_cleanup(&entry.path(), CleanupCheck::ForeignEntry));
        }
        finder_only &= if kind.is_dir() {
            finder_metadata_only_tree(&entry.path())?
        } else {
            kind.is_file() && entry.file_name() == FINDER_FILE
        };
    }
    Ok(finder_only)
}

pub(super) fn clear_finder_metadata_destination(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
        Ok(metadata) if !metadata.is_dir() || !finder_metadata_only_tree(path)? => Ok(false),
        Ok(_) => std::fs::remove_dir_all(path).map(|()| true),
    }
}

#[cfg(unix)]
pub(super) fn sorted_directory_names(
    directory: &Path,
) -> io::Result<Option<Vec<std::ffi::OsString>>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut names = Vec::new();
    for entry in entries {
        names.push(entry?.file_name());
    }
    names.sort();
    Ok(Some(names))
}

#[cfg(unix)]
fn first_unrecorded_entry(
    directory: &Path,
    relative: &Path,
    recorded: &std::collections::BTreeSet<&Path>,
    depth: usize,
    metadata_only: bool,
) -> io::Result<Option<PathBuf>> {
    if depth >= MAX_STAGED_TREE_DEPTH {
        return Err(invalid_cleanup(directory, CleanupCheck::StagedTreeDepth));
    }
    let Some(names) = sorted_directory_names(directory)? else {
        return Ok(None);
    };
    for name in names {
        let path = directory.join(&name);
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| cleanup_step(&path, CleanupCheck::Metadata, error))?;
        let name_relative = relative.join(&name);
        let unrecorded = !recorded.contains(name_relative.as_path());
        if unrecorded
            && unrecorded_entry_requires_attention(&name, metadata.is_file(), metadata_only)
        {
            return Ok(Some(path));
        }
        if metadata.is_dir()
            && let Some(found) =
                first_unrecorded_entry(&path, &name_relative, recorded, depth + 1, metadata_only)?
        {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn first_unrecorded_quarantine_entry(
    quarantine: &Path,
    snapshot: &[SnapshotEntry],
    recorded: &std::collections::BTreeSet<&Path>,
    metadata_only: bool,
) -> io::Result<Option<io::Error>> {
    let Some(names) = sorted_directory_names(quarantine)? else {
        return Ok(None);
    };
    let recorded_indices = snapshot
        .iter()
        .enumerate()
        .map(|(index, entry)| (index.to_string(), entry))
        .collect::<std::collections::BTreeMap<_, _>>();
    for name in names {
        let path = quarantine.join(&name);
        let indexed = name.to_str().and_then(|name| recorded_indices.get(name));
        if let Some(entry) = indexed {
            if std::fs::symlink_metadata(&path)?.file_type().is_dir()
                && let Some(found) = first_unrecorded_entry(
                    &path,
                    &entry.relative,
                    recorded,
                    entry.relative.components().count(),
                    metadata_only,
                )?
            {
                let suffix = found.strip_prefix(&path).map_err(io::Error::other)?;
                return Ok(Some(io::Error::other(Error::MergeCleanupQuarantinedEntry {
                    path: found.clone(),
                    relative: entry.relative.join(suffix),
                    check: CleanupCheck::ForeignEntry,
                })));
            }
        } else if name.to_str() != Some(SNAPSHOT_ROOT_QUARANTINE_NAME) {
            let regular = std::fs::symlink_metadata(&path)?.is_file();
            if unrecorded_entry_requires_attention(&name, regular, metadata_only) {
                return Ok(Some(invalid_cleanup(&path, CleanupCheck::ForeignEntry)));
            }
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn first_foreign_entry(
    search: &ForeignEntrySearch,
    metadata_only: bool,
) -> io::Result<Option<io::Error>> {
    let recorded = search
        .snapshot
        .iter()
        .map(|entry| entry.relative.as_path())
        .collect::<std::collections::BTreeSet<_>>();
    for root in search.roots {
        if let Some(found) =
            first_unrecorded_entry(root, Path::new(""), &recorded, 0, metadata_only)?
        {
            return Ok(Some(invalid_cleanup(&found, CleanupCheck::ForeignEntry)));
        }
    }
    match search.quarantine {
        Some(quarantine) => {
            first_unrecorded_quarantine_entry(quarantine, search.snapshot, &recorded, metadata_only)
        }
        None => Ok(None),
    }
}

#[cfg(unix)]
pub(super) fn validate_cleanup_metadata(search: &ForeignEntrySearch) -> io::Result<()> {
    match first_foreign_entry(search, true)? {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

#[cfg(unix)]
pub(super) fn blocked_by_foreign_entry(
    search: &ForeignEntrySearch,
    path: &Path,
    check: CleanupCheck,
    source: io::Error,
) -> io::Error {
    if !matches!(source.kind(), io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::PermissionDenied)
    {
        return cleanup_step(path, check, source);
    }
    match first_foreign_entry(search, false) {
        Ok(Some(error)) => error,
        Ok(None) => cleanup_step(path, check, source),
        Err(enumeration) => cleanup_step(path, CleanupCheck::DirectoryRead, enumeration),
    }
}

#[cfg(unix)]
pub(super) fn remove_unrecorded_merge_cleanup_staging(
    staging: &Path,
    identity: (u64, u64),
) -> io::Result<()> {
    let roots = [staging];
    let search = ForeignEntrySearch { roots: &roots, snapshot: &[], quarantine: None };
    validate_cleanup_metadata(&search)?;
    if remove_staged_directory_until_done(|| {
        remove_staged_directory_without_checkout(staging, None, FINDER_FILE, identity)
    })
    .map_err(|error| {
        blocked_by_foreign_entry(&search, staging, CleanupCheck::StagingRemoval, error)
    })? {
        Ok(())
    } else {
        Err(blocked_by_foreign_entry(
            &search,
            staging,
            CleanupCheck::StagingRemoval,
            io::ErrorKind::DirectoryNotEmpty.into(),
        ))
    }
}

#[cfg(unix)]
pub(super) fn write_merge_cleanup_pointer(record: &MergeCleanupQuarantineRecord) -> io::Result<()> {
    let path = merge_cleanup_pointer_path(&record.repository_identity, &record.staging)?;
    let pointer = MergeCleanupJournalPointer {
        version: record.version,
        repository_identity: record.repository_identity.clone(),
        staging: record.staging.clone(),
        staging_identity: record.staging_identity,
    };
    let bytes = serde_json::to_vec(&pointer)
        .map_err(|error| cleanup_step(&path, CleanupCheck::JsonEncode, io::Error::other(error)))?;
    crate::atomic_write::publish(&path, &bytes, true)
        .map_err(|error| cleanup_step(&path, CleanupCheck::RecordPublish, error))
}

#[cfg(unix)]
pub(super) fn read_merge_cleanup_pointer(path: &Path) -> io::Result<MergeCleanupJournalPointer> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
pub(super) fn write_merge_cleanup_journal(
    staging: &Path,
    record: &MergeCleanupQuarantineRecord,
    replace: bool,
) -> io::Result<()> {
    use io::Write;

    let path = merge_cleanup_journal_path(staging)?;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let temporary_prefix = merge_cleanup_journal_temporary_prefix(staging)?;
    let bytes = serde_json::to_vec(record)
        .map_err(|error| cleanup_step(&path, CleanupCheck::JsonEncode, io::Error::other(error)))?;
    validate_cleanup(
        bytes.len() as u64 <= MAX_QUARANTINE_RECORD_BYTES,
        &path,
        CleanupCheck::RecordBound,
    )?;
    if replace {
        let mut file = tempfile::Builder::new()
            .prefix(&temporary_prefix)
            .tempfile_in(root)
            .map_err(|error| cleanup_step(root, CleanupCheck::TemporaryCreate, error))?;
        file.write_all(&bytes)
            .map_err(|error| cleanup_step(file.path(), CleanupCheck::RecordWrite, error))?;
        file.as_file()
            .sync_all()
            .map_err(|error| cleanup_step(file.path(), CleanupCheck::RecordSync, error))?;
        file.persist(&path)
            .map_err(|error| cleanup_step(&path, CleanupCheck::RecordPublish, error.error))?;
        sync_cleanup_directory(root)
    } else {
        crate::atomic_write::publish_prefixed(&path, &bytes, true, &temporary_prefix)
            .map_err(|error| cleanup_step(&path, CleanupCheck::RecordPublish, error))
    }
}

#[cfg(unix)]
pub(super) fn merge_cleanup_journal_temporary_prefix(staging: &Path) -> io::Result<String> {
    let name = staging
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Utf8Name))?;
    let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
    validate_cleanup(
        nonce.is_some_and(|bytes| {
            bytes.len() == STAGING_NONCE_BYTES * 2
                && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
        }),
        staging,
        CleanupCheck::StagingNonce,
    )?;
    Ok(format!(".{name}.tmp-"))
}

#[cfg(unix)]
pub(super) fn remove_merge_cleanup_journal_temporaries(staging: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let prefix = merge_cleanup_journal_temporary_prefix(staging)?;
    for entry in std::fs::read_dir(root)
        .map_err(|error| cleanup_step(root, CleanupCheck::DirectoryRead, error))?
    {
        let entry =
            entry.map_err(|error| cleanup_step(root, CleanupCheck::DirectoryRead, error))?;
        let name = entry.file_name();
        let temporary_suffix = name.as_bytes().strip_prefix(prefix.as_bytes());
        let temporary = temporary_suffix.is_some_and(|suffix| {
            !suffix.is_empty() && suffix.iter().all(|byte| byte.is_ascii_alphanumeric())
        });
        if !temporary && name != FINDER_FILE {
            continue;
        }
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|error| cleanup_step(&entry.path(), CleanupCheck::Metadata, error))?;
        validate_cleanup(metadata.is_file(), &entry.path(), CleanupCheck::RegularFile)?;
        validate_cleanup(metadata.nlink() == 1, &entry.path(), CleanupCheck::SingleLink)?;
        std::fs::remove_file(entry.path())
            .map_err(|error| cleanup_step(&entry.path(), CleanupCheck::FileRemoval, error))?;
    }
    sync_cleanup_directory(root)
}

#[cfg(unix)]
pub(super) fn read_merge_cleanup_journal(path: &Path) -> io::Result<MergeCleanupQuarantineRecord> {
    read_merge_cleanup_json(path)
}

#[cfg(unix)]
pub(super) fn merge_cleanup_metadata(path: &Path) -> io::Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(cleanup_step(path, CleanupCheck::Metadata, error)),
    }
}
