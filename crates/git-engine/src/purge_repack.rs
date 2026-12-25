use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{CStr, OsStr};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, SystemTime};

use git2::{
    ErrorCode, FileMode, ObjectFormat, ObjectType, Odb, OdbLookupFlags, Oid, PackBuilderStage,
    Repository,
};
use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::history_purge::PurgeFinalized;
use tempfile::{TempDir, TempPath};

use crate::atomic_write::sync_file;
use crate::git_environment::optional_config;
use crate::history_purge::ContentRule;
use crate::repository::{git_err, open_repository_directory, open_repository_from_worktree};
use crate::validation::{is_absent, parse_repository_oid, repository_oid_hex_len};

const OPERATION: &str = "purge_repack";
const OBJECTS_DIR: &str = "objects";
const PACK_DIR: &str = "pack";
const MULTI_PACK_INDEX_PREFIX: &str = "multi-pack-index";
const COMMIT_GRAPH: &str = "info/commit-graph";
const COMMIT_GRAPH_CHAIN_DIR: &str = "info/commit-graphs";
const SHALLOW_FILE: &str = "shallow";
const GRAFTS_FILE: &str = "info/grafts";
const GRAFTS_COMMENT: char = '#';
const GC_LOCK_FILE: &str = "gc.pid";
const GC_LOCK_FILE_LOCK: &str = "gc.pid.lock";
const STALE_AFTER: Duration = Duration::from_secs(12 * 60 * 60);
const MAINTENANCE_LOCK: &str = "maintenance.lock";
const INDEX_LOCK: &str = "index.lock";
const LOCK_SUFFIX: &[u8] = b".lock";
const OWNER_FILE: &str = "owner";
const QUARANTINE_PREFIX: &str = "tmp_objdir-purge-";
const TEMPORARY_PREFIXES: [&str; 1] = ["tmp_"];
const PACK_TEMPORARY_PREFIXES: [&str; 3] = ["tmp_", ".tmp-", "pack_git2_"];
const PACK_NAME_PREFIX: &str = "pack-";
const DERIVED_EXTENSIONS: [&str; 4] = [INDEX_EXTENSION, "bitmap", "rev", "mtimes"];
const MODULES_DIR: &str = "modules";
const WORKTREES_DIR: &str = "worktrees";
const WORKTREE_STATE: [&str; 4] = [HEAD, "index", REFLOGS_DIR, REFS_DIR];
const REFS_DIR: &str = "refs";
const PER_WORKTREE_REF_PREFIXES: [&[u8]; 3] =
    [b"refs/bisect/", b"refs/worktree/", b"refs/rewritten/"];
const GC_LOCK_FIELD_SEPARATOR: char = ' ';
const HOST_NAME_BYTES: usize = 256;
const PACK_EXTENSION: &str = "pack";
const INDEX_EXTENSION: &str = "idx";
const KEEP_EXTENSION: &str = "keep";
const PROMISOR_EXTENSION: &str = "promisor";
const PACK_SIBLING_EXTENSIONS: [&str; 5] =
    [PACK_EXTENSION, INDEX_EXTENSION, "bitmap", "rev", "mtimes"];
const KEEP_REASON: &str =
    "which a .keep file protects from repacking; remove the .keep file and finalize again";
const PROMISOR_REASON: &str = "which came from the remote of a partial clone and is never repacked; purge a full clone instead";
const PACK_INDEX_SIGNATURE: &[u8] = b"\xfftOc";
const PACK_INDEX_HEADER_BYTES: usize = 8;
const PACK_FANOUT_BYTES: usize = 1024;
const WORD_BYTES: usize = 4;
const HEAD: &str = "HEAD";
const STASH: &[u8] = b"refs/stash";
const REBASE_ROOT_FILES: [&str; 4] = [
    "rebase-merge/orig-head",
    "rebase-merge/autostash",
    "rebase-apply/orig-head",
    "rebase-apply/autostash",
];
const OPERATION_PATHS: [&str; 11] = [
    "MERGE_HEAD",
    "MERGE_AUTOSTASH",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "BISECT_HEAD",
    "BISECT_EXPECTED_REV",
    "BISECT_START",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
];
const AUTO_MERGE: &str = "AUTO_MERGE";
const PSEUDO_REF_SUFFIX: &str = "_HEAD";
const PRECIOUS_OBJECTS_EXTENSION: &str = "extensions.preciousObjects";
const PRECIOUS_OBJECTS: &str = "extensions.preciousObjects is set; purge refuses destructive gc on preciousObjects repositories";
const PARTIAL_CLONE_EXTENSION: &str = "extensions.partialClone";
const REFSTORAGE_EXTENSION: &str = "extensions.refStorage";
const REFTABLE_VALUE: &str = "reftable";
const SHARED_REPOSITORY: &str = "core.sharedRepository";
const READ_BITS: u32 = 0o444;
const GROUP_READ_BITS: u32 = 0o440;
const OWNER_BITS: u32 = 0o600;
const CHECKPOINT_STRIDE: usize = 512;
const PACKBUILDER_AUTO_THREADS: u32 = 0;
const PACK_POLL: Duration = Duration::from_millis(250);
const REFLOGS_DIR: &str = "logs";
const REFLOG_OID_FIELDS: usize = 2;
const MAIN_HEAD_REFLOG: &str = "the HEAD reflog of the main checkout; finalize this purge from the main checkout, which clears that reflog";
const UNEXAMINED_REFLOG: &str =
    "is the reflog of a deleted reference and names commits whose content this purge cannot check";
const UNEXAMINED_REFLOG_REMEDY: &str = "create a branch at the commits to keep them, or delete that file to let them go, and finalize again";
const KEPT_PLACE: &str = "which a .keep file protects from repacking";
const PROMISOR_PLACE: &str = "which came from the remote of a partial clone";
const REPLACE_REF_PREFIX: &[u8] = b"refs/replace/";
const PARENT_HEADER: &[u8] = b"parent ";
const COUNT_SEPARATOR: char = ' ';
const ALTERNATES_FILE: &str = "info/alternates";
const GRAFTED_PARENT: &str = "the parent of a commit that info/grafts hides";
const REUC_SIGNATURE: &[u8; 4] = b"REUC";
const CACHE_TREE_SIGNATURE: &[u8; 4] = b"TREE";
const CACHE_TREE_INVALID_COUNT: &str = "-1";
const INDEX_SIGNATURE: &[u8; 4] = b"DIRC";
const INDEX_HEADER_BYTES: usize = 12;
const INDEX_MODE_OFFSET: usize = 24;
const INDEX_FIXED_STAT_BYTES: usize = 40;
const INDEX_FLAGS_BYTES: usize = 2;
const INDEX_EXTENDED_FLAG: u16 = 0x4000;
const INDEX_EXTENDED_EXTRA_BYTES: usize = 2;
const INDEX_PAD_ALIGN: usize = 8;
const EXTENSION_HEADER_BYTES: usize = 8;
const HEX_DIGITS_PER_BYTE: usize = 2;
const TRUNCATED: &str = "the file is truncated";
const CHANGED: &str = "purged content became reachable while finalize ran; run finalize again";
const WRITER_STOPPED: &str = "the pack writer stopped without a result";

fn refused(reason: impl Into<String>) -> Error {
    Error::HistoryPurgeRefused { reason: reason.into() }
}

fn file_error(path: &Path, error: &std::io::Error) -> Error {
    refused(format!("{}: {error}", path.display()))
}

fn local_hostname() -> Result<String, Error> {
    let mut buffer = [0_u8; HOST_NAME_BYTES];
    let result =
        unsafe { libc::gethostname(buffer.as_mut_ptr().cast::<libc::c_char>(), buffer.len()) };
    if result != 0 {
        return Err(refused(std::io::Error::last_os_error().to_string()));
    }
    let name = CStr::from_bytes_until_nul(&buffer).map_err(|error| refused(error.to_string()))?;
    Ok(name.to_string_lossy().into_owned())
}

fn owner_line() -> Result<String, Error> {
    Ok(format!("{}{GC_LOCK_FIELD_SEPARATOR}{}", std::process::id(), local_hostname()?))
}

pub(crate) fn owned_quarantine(parent: &Path, prefix: &str) -> Result<TempDir, Error> {
    let quarantine = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(parent)
        .map_err(|error| file_error(parent, &error))?;
    let owner = quarantine.path().join(OWNER_FILE);
    fs::write(&owner, owner_line()?).map_err(|error| file_error(&owner, &error))?;
    Ok(quarantine)
}

fn is_recent(modified: SystemTime) -> bool {
    SystemTime::now().checked_sub(STALE_AFTER).is_none_or(|oldest| modified > oldest)
}

fn claim_gc_lock(commondir: &Path) -> Result<TempPath, Error> {
    let path = commondir.join(GC_LOCK_FILE);
    let pending = commondir.join(GC_LOCK_FILE_LOCK);
    let create = || fs::OpenOptions::new().write(true).create_new(true).open(&pending);
    let mut created = create();
    if matches!(&created, Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists)
        && lock_owner_lives(&pending)? == Some(false)
    {
        remove_file_if_present(&pending)?;
        created = create();
    }
    let mut file = created.map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            refused(format!(
                "{} exists: another git gc is starting, or one was stopped; remove the file if no git process runs in this repository",
                pending.display()
            ))
        } else {
            file_error(&pending, &error)
        }
    })?;
    let claimed =
        TempPath::try_from_path(&pending).map_err(|error| file_error(&pending, &error))?;
    file.write_all(owner_line()?.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| file_error(&pending, &error))?;
    if gc_is_running(&path)? {
        return Err(refused(format!("another repack or gc already holds {}", path.display())));
    }
    claimed.persist(&path).map_err(|error| file_error(&path, &error.error))?;
    TempPath::try_from_path(&path).map_err(|error| file_error(&path, &error))
}

fn gc_is_running(path: &Path) -> Result<bool, Error> {
    Ok(changed_recently(path)? && lock_owner_lives(path)? == Some(true))
}

fn changed_recently(path: &Path) -> Result<bool, Error> {
    match fs::metadata(path).and_then(|metadata| metadata.modified()) {
        Ok(modified) => Ok(is_recent(modified)),
        Err(error) if is_absent(&error) => Ok(false),
        Err(error) => Err(file_error(path, &error)),
    }
}

fn refuse_running_writer(lock: &Path) -> Result<(), Error> {
    if changed_recently(lock)? {
        return Err(refused(format!(
            "{} exists: a git process may be writing in this repository; finalize again when it has ended, or remove the file if no git process runs",
            lock.display()
        )));
    }
    Ok(())
}

fn lock_owner_lives(path: &Path) -> Result<Option<bool>, Error> {
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(error) if is_absent(&error) => return Ok(None),
        Err(error) => return Err(file_error(path, &error)),
    };
    let text = String::from_utf8_lossy(&content);
    let mut fields = text.split_whitespace();
    let (Some(process), Some(host)) = (fields.next(), fields.next()) else {
        return Ok(None);
    };
    let Ok(process) = process.parse::<i32>() else {
        return Ok(None);
    };
    if host != local_hostname()? {
        return Ok(Some(true));
    }
    let Some(process) = (process > 0).then(|| Pid::from_raw(process)).flatten() else {
        return Ok(None);
    };
    Ok(Some(test_kill_process(process) != Err(Errno::SRCH)))
}

pub(crate) fn shallow_boundaries(repo: &Repository) -> Result<HashSet<Oid>, Error> {
    let path = repo.commondir().join(SHALLOW_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(error) => return Err(refused(error.to_string())),
    };
    let mut boundaries = HashSet::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        boundaries.insert(
            parse_repository_oid(repo, line)
                .map_err(|_| refused(format!("unreadable shallow boundary {line}")))?,
        );
    }
    Ok(boundaries)
}

fn grafted_commits(repo: &Repository) -> Result<HashSet<Oid>, Error> {
    let path = repo.commondir().join(GRAFTS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if is_absent(&error) => return Ok(HashSet::new()),
        Err(error) => return Err(file_error(&path, &error)),
    };
    text.lines()
        .filter(|line| !line.starts_with(GRAFTS_COMMENT))
        .filter_map(|line| line.split_whitespace().next())
        .map(|commit| {
            parse_repository_oid(repo, commit)
                .map_err(|_| refused(format!("unreadable grafts entry {commit}")))
        })
        .collect()
}

pub(crate) fn is_partial_clone(repo: &Repository) -> Result<bool, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    Ok(optional_config(config.get_string(PARTIAL_CLONE_EXTENSION), OPERATION)?.is_some())
}

fn uses_reftable(repo: &Repository) -> Result<bool, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    Ok(optional_config(config.get_string(REFSTORAGE_EXTENSION), OPERATION)?
        .is_some_and(|storage| storage.eq_ignore_ascii_case(REFTABLE_VALUE)))
}

fn refuse_precious_objects(repo: &Repository) -> Result<(), Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match optional_config(config.get_bool(PRECIOUS_OBJECTS_EXTENSION), OPERATION)? {
        Some(true) => Err(refused(PRECIOUS_OBJECTS)),
        Some(false) | None => Ok(()),
    }
}

fn objects_directory(repo: &Repository) -> PathBuf {
    repo.commondir().join(OBJECTS_DIR)
}

fn directory_entries(directory: &Path) -> Result<Vec<fs::DirEntry>, Error> {
    match fs::read_dir(directory).and_then(Iterator::collect) {
        Ok(entries) => Ok(entries),
        Err(error) if is_absent(&error) => Ok(Vec::new()),
        Err(error) => Err(file_error(directory, &error)),
    }
}

fn exists(path: &Path) -> Result<bool, Error> {
    path.try_exists().map_err(|error| file_error(path, &error))
}

fn is_present(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if is_absent(&error) => Ok(false),
        Err(error) => Err(file_error(path, &error)),
    }
}

type Identity = (u64, u64);

fn identity(path: &Path) -> Result<Option<Identity>, Error> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some((metadata.dev(), metadata.ino()))),
        Err(error) if is_absent(&error) => Ok(None),
        Err(error) => Err(file_error(path, &error)),
    }
}

fn canonical(path: &Path) -> Result<PathBuf, Error> {
    fs::canonicalize(path).map_err(|error| file_error(path, &error))
}

struct FileSnapshot {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    is_file: bool,
}

impl FileSnapshot {
    fn of(path: PathBuf) -> Result<Self, Error> {
        let metadata = fs::symlink_metadata(&path).map_err(|error| file_error(&path, &error))?;
        let modified = metadata.modified().map_err(|error| file_error(&path, &error))?;
        Ok(Self { path, modified, len: metadata.len(), is_file: metadata.is_file() })
    }

    fn is_unchanged(&self) -> Result<bool, Error> {
        match fs::symlink_metadata(&self.path)
            .and_then(|metadata| Ok((metadata.modified()?, metadata.len())))
        {
            Ok(current) => Ok(current == (self.modified, self.len)),
            Err(error) if is_absent(&error) => Ok(false),
            Err(error) => Err(file_error(&self.path, &error)),
        }
    }
}

struct PackIndex {
    path: PathBuf,
    bytes: Vec<u8>,
    first_name: usize,
    stride: usize,
    count: usize,
}

impl PackIndex {
    fn read(path: PathBuf, id_bytes: usize) -> Result<Self, Error> {
        let bytes = fs::read(&path).map_err(|error| file_error(&path, &error))?;
        let (header, offset_bytes) = if bytes.starts_with(PACK_INDEX_SIGNATURE) {
            (PACK_INDEX_HEADER_BYTES, 0)
        } else {
            (0, WORD_BYTES)
        };
        let names = header + PACK_FANOUT_BYTES;
        let count = read_u32_be(&bytes, names - WORD_BYTES)? as usize;
        let stride = offset_bytes + id_bytes;
        let is_whole = count
            .checked_mul(stride)
            .and_then(|length| length.checked_add(names))
            .is_some_and(|end| end <= bytes.len());
        if !is_whole {
            return Err(refused(format!("{}: {TRUNCATED}", path.display())));
        }
        Ok(Self { path, bytes, first_name: names + offset_bytes, stride, count })
    }

    fn contains(&self, oid: Oid) -> bool {
        let wanted = oid.as_bytes();
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let middle = low + (high - low) / 2;
            let start = self.first_name + middle * self.stride;
            match self.bytes[start..start + wanted.len()].cmp(wanted) {
                Ordering::Less => low = middle + 1,
                Ordering::Greater => high = middle,
                Ordering::Equal => return true,
            }
        }
        false
    }
}

fn checked_trailer<D: Digest + Write>(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut file = fs::File::open(path)?;
    let width = <D as Digest>::output_size();
    let Some(body) = file.metadata()?.len().checked_sub(width as u64) else {
        return Ok(None);
    };
    let mut hasher = D::new();
    std::io::copy(&mut (&mut file).take(body), &mut hasher)?;
    let mut trailer = vec![0_u8; width];
    file.read_exact(&mut trailer)?;
    let is_intact = hasher.finalize()[..] == trailer[..];
    Ok(is_intact.then_some(trailer))
}

fn verified_pack(repo: &Repository, pack: &Path) -> Result<PackIndex, Error> {
    let trailer = |path: &Path| {
        let checked = if repo.object_format() == ObjectFormat::Sha256 {
            checked_trailer::<Sha256>(path)
        } else {
            checked_trailer::<Sha1>(path)
        };
        checked
            .map_err(|error| file_error(path, &error))?
            .ok_or_else(|| refused(format!("{}: the checksum does not match", path.display())))
    };
    let index = pack.with_extension(INDEX_EXTENSION);
    let (pack_checksum, index_checksum) = (trailer(pack)?, trailer(&index)?);
    let index = PackIndex::read(index, oid_byte_len(repo)?)?;
    let recorded = [pack_checksum, index_checksum].concat();
    if !index.bytes.ends_with(&recorded) {
        return Err(refused(format!("{} belongs to another pack", index.path.display())));
    }
    Ok(index)
}

#[derive(Default)]
struct Packs {
    replaced: Vec<FileSnapshot>,
    retained: Vec<(PackIndex, &'static str)>,
    objects: usize,
}

impl Packs {
    fn has_promisor(&self) -> bool {
        self.retained.iter().any(|(_, reason)| *reason == PROMISOR_REASON)
    }
}

fn read_packs(repo: &Repository) -> Result<Packs, Error> {
    let id_bytes = oid_byte_len(repo)?;
    let mut packs = Packs::default();
    for entry in directory_entries(&objects_directory(repo).join(PACK_DIR))? {
        let path = entry.path();
        let index = path.with_extension(INDEX_EXTENSION);
        if path.extension().and_then(OsStr::to_str) != Some(PACK_EXTENSION) || !exists(&index)? {
            continue;
        }
        let pack = FileSnapshot::of(path)?;
        let index = PackIndex::read(index, id_bytes)?;
        packs.objects += index.count;
        if exists(&pack.path.with_extension(PROMISOR_EXTENSION))? {
            packs.retained.push((index, PROMISOR_REASON));
        } else if exists(&pack.path.with_extension(KEEP_EXTENSION))? {
            packs.retained.push((index, KEEP_REASON));
        } else {
            packs.replaced.push(pack);
        }
    }
    Ok(packs)
}

fn read_loose(
    repo: &Repository,
    objects: &Path,
    skipped: &HashSet<Identity>,
) -> Result<Vec<(Oid, FileSnapshot)>, Error> {
    let mut found = Vec::new();
    for shard in directory_entries(objects)? {
        let shard_name = shard.file_name();
        if shard_name.len() != HEX_DIGITS_PER_BYTE
            || identity(&shard.path())?.is_some_and(|shard| skipped.contains(&shard))
        {
            continue;
        }
        for file in directory_entries(&shard.path())? {
            let name = [shard_name.as_bytes(), file.file_name().as_bytes()].concat();
            if let Some(oid) = hex_oid(repo, &name)? {
                found.push((oid, FileSnapshot::of(file.path())?));
            }
        }
    }
    Ok(found)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LeftoverKind {
    Temporary,
    PackWithoutIndex,
    IndexWithoutPack,
}

struct Leftover {
    path: PathBuf,
    changed: SystemTime,
    kind: LeftoverKind,
}

fn last_change(path: &Path) -> Result<Option<SystemTime>, Error> {
    let mut latest: Option<SystemTime> = None;
    let mut pending = vec![path.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if is_absent(&error) => continue,
            Err(error) => return Err(file_error(&path, &error)),
        };
        let modified = metadata.modified().map_err(|error| file_error(&path, &error))?;
        latest = latest.max(Some(modified));
        if metadata.is_dir() {
            pending.extend(directory_entries(&path)?.iter().map(fs::DirEntry::path));
        }
    }
    Ok(latest)
}

impl Leftover {
    fn is_in_use(&self) -> Result<bool, Error> {
        Ok(self.kind != LeftoverKind::IndexWithoutPack
            && is_recent(self.changed)
            && lock_owner_lives(&self.path.join(OWNER_FILE))? != Some(false))
    }

    fn remove(&self) -> Result<(), Error> {
        let is_complete_now = self.kind != LeftoverKind::Temporary
            && exists(&self.path.with_extension(PACK_EXTENSION))?
            && exists(&self.path.with_extension(INDEX_EXTENSION))?;
        if is_complete_now || last_change(&self.path)? != Some(self.changed) {
            return Ok(());
        }
        let metadata =
            fs::symlink_metadata(&self.path).map_err(|error| file_error(&self.path, &error))?;
        if metadata.is_dir() {
            remove_dir_if_present(&self.path)
        } else {
            remove_file_if_present(&self.path)
        }
    }
}

fn starts_with_any(name: &OsStr, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| name.as_bytes().starts_with(prefix.as_bytes()))
}

fn read_leftovers(repo: &Repository) -> Result<Vec<Leftover>, Error> {
    let objects = objects_directory(repo);
    let mut found = Vec::new();
    for entry in directory_entries(&objects)? {
        if starts_with_any(&entry.file_name(), &TEMPORARY_PREFIXES) {
            found.push((entry.path(), LeftoverKind::Temporary));
        } else if entry.file_name().len() == HEX_DIGITS_PER_BYTE {
            found.extend(
                directory_entries(&entry.path())?
                    .iter()
                    .filter(|file| starts_with_any(&file.file_name(), &TEMPORARY_PREFIXES))
                    .map(|file| (file.path(), LeftoverKind::Temporary)),
            );
        }
    }
    for entry in directory_entries(&objects.join(PACK_DIR))? {
        let (name, path) = (entry.file_name(), entry.path());
        let extension = path.extension().and_then(OsStr::to_str);
        if starts_with_any(&name, &PACK_TEMPORARY_PREFIXES) {
            found.push((path, LeftoverKind::Temporary));
        } else if extension == Some(PACK_EXTENSION) {
            if !exists(&path.with_extension(INDEX_EXTENSION))? {
                found.push((path, LeftoverKind::PackWithoutIndex));
            }
        } else if starts_with_any(&name, &[PACK_NAME_PREFIX])
            && extension.is_some_and(|extension| DERIVED_EXTENSIONS.contains(&extension))
            && !exists(&path.with_extension(PACK_EXTENSION))?
        {
            found.push((path, LeftoverKind::IndexWithoutPack));
        }
    }
    let mut leftovers = Vec::new();
    for (path, kind) in found {
        if let Some(changed) = last_change(&path)? {
            leftovers.push(Leftover { path, changed, kind });
        }
    }
    Ok(leftovers)
}

fn refuse_leftovers_in_use(leftovers: &[Leftover]) -> Result<(), Error> {
    let mut used = Vec::new();
    for leftover in leftovers {
        if leftover.is_in_use()? {
            used.push(leftover.path.display().to_string());
        }
    }
    if used.is_empty() {
        return Ok(());
    }
    Err(refused(format!(
        "temporary object files changed within the last 12 hours stay because a git process may still use them: {}; finalize again when it has ended, or remove them if no git process runs",
        used.join(", ")
    )))
}

fn hex_oid(repo: &Repository, field: &[u8]) -> Result<Option<Oid>, Error> {
    let width = repository_oid_hex_len(repo).map_err(|error| git_err(OPERATION, error))?;
    if field.len() != width || !field.iter().all(u8::is_ascii_hexdigit) {
        return Ok(None);
    }
    let text = std::str::from_utf8(field).map_err(|error| refused(error.to_string()))?;
    parse_repository_oid(repo, text).map(Some).map_err(|error| git_err(OPERATION, error))
}

enum Adoption {
    Adopted,
    Incomplete,
    Unexamined,
    Tainted,
}

fn mark(set: &mut HashSet<Oid>, oid: Oid, reached_from: &HashMap<Oid, Option<Oid>>) {
    let mut next = Some(oid);
    while let Some(oid) = next {
        set.insert(oid);
        next = reached_from.get(&oid).copied().flatten();
    }
}

enum Lookup {
    Found(ObjectType),
    Optional,
    Missing,
}

pub(crate) struct Walker<'repo> {
    repo: &'repo Repository,
    shallow: HashSet<Oid>,
    grafted: HashSet<Oid>,
    partial_clone: bool,
    reachable: HashSet<Oid>,
    commits: HashSet<Oid>,
    tainted: HashSet<Oid>,
    incomplete: HashSet<Oid>,
    adopts_only_known_blobs: bool,
    unexamined: HashSet<Oid>,
    pending: Vec<(Oid, ObjectType)>,
    processed: usize,
}

impl<'repo> Walker<'repo> {
    pub(crate) fn new(repo: &'repo Repository, shallow: HashSet<Oid>) -> Self {
        Self::with_partial_clone(repo, shallow, false)
    }

    pub(crate) fn with_partial_clone(
        repo: &'repo Repository,
        shallow: HashSet<Oid>,
        partial_clone: bool,
    ) -> Self {
        Self {
            repo,
            shallow,
            grafted: HashSet::new(),
            partial_clone,
            reachable: HashSet::new(),
            commits: HashSet::new(),
            tainted: HashSet::new(),
            incomplete: HashSet::new(),
            adopts_only_known_blobs: false,
            unexamined: HashSet::new(),
            pending: Vec::new(),
            processed: 0,
        }
    }

    pub(crate) fn into_reachable_commits(self) -> (HashSet<Oid>, HashSet<Oid>) {
        (self.reachable, self.commits)
    }

    pub(crate) fn enqueue(&mut self, oid: Oid) -> Result<(), Error> {
        if self.reachable.contains(&oid) {
            return Ok(());
        }
        let kind = match self.lookup(oid)? {
            Lookup::Found(kind) => kind,
            Lookup::Optional => return Ok(()),
            Lookup::Missing => {
                return Err(refused(format!("missing object {oid}, required to be reachable")));
            }
        };
        self.reachable.insert(oid);
        if kind == ObjectType::Commit {
            self.commits.insert(oid);
        }
        if kind != ObjectType::Blob {
            self.pending.push((oid, kind));
        }
        Ok(())
    }

    pub(crate) fn drain(
        &mut self,
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        while let Some((oid, kind)) = self.pending.pop() {
            for link in self.links(oid, kind)? {
                self.enqueue(link)?;
            }
            self.tick(checkpoint)?;
        }
        Ok(())
    }

    fn adopt(
        &mut self,
        root: Oid,
        forbidden: &HashSet<Oid>,
        rule: &ContentRule<'_>,
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<Adoption, Error> {
        let mut reached_from = HashMap::from([(root, None)]);
        let mut found = Vec::new();
        let mut pending = vec![root];
        let (mut is_tainted, mut is_complete, mut is_examined) = (false, true, true);
        while let Some(oid) = pending.pop() {
            if self.reachable.contains(&oid) {
                continue;
            }
            if forbidden.contains(&oid) || self.tainted.contains(&oid) {
                mark(&mut self.tainted, oid, &reached_from);
                is_tainted = true;
                continue;
            }
            let lookup =
                if self.incomplete.contains(&oid) { Lookup::Missing } else { self.lookup(oid)? };
            let kind = match lookup {
                Lookup::Found(kind) => kind,
                Lookup::Optional => continue,
                Lookup::Missing => {
                    mark(&mut self.incomplete, oid, &reached_from);
                    is_complete = false;
                    continue;
                }
            };
            found.push((oid, kind));
            if self.adopts_only_known_blobs && kind == ObjectType::Blob {
                self.unexamined.insert(oid);
                is_examined = false;
            }
            for link in self.links(oid, kind)? {
                if let Entry::Vacant(entry) = reached_from.entry(link) {
                    entry.insert(Some(oid));
                    pending.push(link);
                }
            }
            self.tick(checkpoint)?;
        }
        if is_complete {
            for (oid, kind) in &found {
                let is_root_tree = *kind == ObjectType::Tree && *oid == root;
                if (is_root_tree || *kind == ObjectType::Commit) && rule.examine(*oid, *kind)? {
                    mark(&mut self.tainted, *oid, &reached_from);
                    is_tainted = true;
                }
                self.tick(checkpoint)?;
            }
        }
        if is_tainted {
            return Ok(Adoption::Tainted);
        }
        if !is_complete {
            return Ok(Adoption::Incomplete);
        }
        if !is_examined {
            return Ok(Adoption::Unexamined);
        }
        for (oid, kind) in found {
            self.reachable.insert(oid);
            if kind == ObjectType::Commit {
                self.commits.insert(oid);
            }
        }
        Ok(Adoption::Adopted)
    }

    fn tick(&mut self, checkpoint: &dyn Fn() -> Result<(), Error>) -> Result<(), Error> {
        self.processed += 1;
        if self.processed.is_multiple_of(CHECKPOINT_STRIDE) {
            checkpoint()?;
        }
        Ok(())
    }

    fn lookup(&self, oid: Oid) -> Result<Lookup, Error> {
        match self.repo.odb().and_then(|odb| odb.read_header(oid)) {
            Ok((_, kind)) => Ok(Lookup::Found(kind)),
            Err(error) if error.code() != ErrorCode::NotFound => Err(git_err(OPERATION, error)),
            Err(_) if self.partial_clone => Ok(Lookup::Optional),
            Err(_) => {
                for kind in [ObjectType::Blob, ObjectType::Tree] {
                    let empty = Oid::hash_object_ext(kind, &[], self.repo.object_format())
                        .map_err(|error| git_err(OPERATION, error))?;
                    if empty == oid {
                        return Ok(Lookup::Optional);
                    }
                }
                Ok(Lookup::Missing)
            }
        }
    }

    fn links(&self, oid: Oid, kind: ObjectType) -> Result<Vec<Oid>, Error> {
        match kind {
            ObjectType::Blob => Ok(Vec::new()),
            ObjectType::Tree => self.tree_links(oid),
            ObjectType::Commit => self.commit_links(oid),
            ObjectType::Tag => {
                let tag = self.repo.find_tag(oid).map_err(|error| git_err(OPERATION, error))?;
                Ok(vec![tag.target_id()])
            }
            other => Err(refused(format!("object {oid} has unexpected kind {other:?}"))),
        }
    }

    fn commit_links(&self, oid: Oid) -> Result<Vec<Oid>, Error> {
        let commit = self.repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        let mut links = vec![commit.tree_id()];
        if self.shallow.contains(&oid) {
            return Ok(links);
        }
        links.extend(commit.parent_ids());
        if self.grafted.contains(&oid) {
            for parent in recorded_parents(self.repo, oid)? {
                if !links.contains(&parent) && !matches!(self.lookup(parent)?, Lookup::Missing) {
                    links.push(parent);
                }
            }
        }
        Ok(links)
    }

    fn tree_links(&self, oid: Oid) -> Result<Vec<Oid>, Error> {
        let tree = self.repo.find_tree(oid).map_err(|error| git_err(OPERATION, error))?;
        let mut links = Vec::with_capacity(tree.len());
        for entry in tree.iter() {
            match entry.kind() {
                Some(ObjectType::Commit) => {}
                Some(ObjectType::Tree | ObjectType::Blob) => links.push(entry.id()),
                other => {
                    return Err(refused(format!(
                        "tree {oid} entry {} has unsupported kind {other:?}",
                        String::from_utf8_lossy(entry.name_bytes())
                    )));
                }
            }
        }
        Ok(links)
    }
}

fn recorded_parents(repo: &Repository, oid: Oid) -> Result<Vec<Oid>, Error> {
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let commit = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
    let mut parents = Vec::new();
    for line in commit.data().split(|byte| *byte == b'\n').take_while(|line| !line.is_empty()) {
        if let Some(parent) = line.strip_prefix(PARENT_HEADER) {
            parents.push(
                hex_oid(repo, parent)?
                    .ok_or_else(|| refused(format!("commit {oid} has an unreadable parent")))?,
            );
        }
    }
    Ok(parents)
}

fn files_below(root: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut found = Vec::new();
    let mut visited = HashSet::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if is_absent(&error) => {
                if is_present(&path)? {
                    found.push(path);
                }
                continue;
            }
            Err(error) => return Err(file_error(&path, &error)),
        };
        if metadata.is_file() {
            found.push(path);
        } else if metadata.is_dir() && visited.insert((metadata.dev(), metadata.ino())) {
            pending.extend(directory_entries(&path)?.iter().map(fs::DirEntry::path));
        }
    }
    Ok(found)
}

fn file_oids(
    repo: &Repository,
    path: &Path,
    fields: impl Fn(&[u8]) -> Vec<&[u8]>,
) -> Result<Vec<Oid>, Error> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if is_absent(&error) => return Ok(Vec::new()),
        Err(error) => return Err(file_error(path, &error)),
    };
    let mut oids = Vec::new();
    for line in BufReader::new(file).split(b'\n') {
        let line = line.map_err(|error| file_error(path, &error))?;
        for field in fields(&line) {
            if let Some(oid) = hex_oid(repo, field)?
                && oids.last() != Some(&oid)
            {
                oids.push(oid);
            }
        }
    }
    Ok(oids)
}

fn state_oids(repo: &Repository, path: &Path) -> Result<Vec<Oid>, Error> {
    file_oids(repo, path, |line| line.split(|byte| !byte.is_ascii_hexdigit()).collect())
}

fn reflog_file_oids(repo: &Repository, path: &Path) -> Result<Vec<Oid>, Error> {
    file_oids(repo, path, |line| line.split(|byte| *byte == b' ').take(REFLOG_OID_FIELDS).collect())
}

struct Reflog {
    name: Vec<u8>,
    file: Option<PathBuf>,
    oids: Vec<Oid>,
}

fn reflogs(repo: &Repository) -> Result<Vec<Reflog>, Error> {
    if uses_reftable(repo)? {
        return reftable_reflogs(repo);
    }
    let root = repo.path().join(REFLOGS_DIR);
    files_below(&root)?
        .into_iter()
        .map(|path| {
            let name = path.strip_prefix(&root).map_err(|error| refused(error.to_string()))?;
            Ok(Reflog {
                name: name.as_os_str().as_bytes().to_vec(),
                oids: reflog_file_oids(repo, &path)?,
                file: Some(path),
            })
        })
        .collect()
}

fn reftable_reflogs(repo: &Repository) -> Result<Vec<Reflog>, Error> {
    let mut names = vec![HEAD.to_owned()];
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        names.push(reference.name().map_err(|error| git_err(OPERATION, error))?.to_owned());
    }
    let mut found = Vec::new();
    for name in names {
        match repo.reflog(&name) {
            Ok(reflog) => {
                let oids =
                    reflog.iter().flat_map(|entry| [entry.id_old(), entry.id_new()]).collect();
                found.push(Reflog { name: name.into_bytes(), file: None, oids });
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    Ok(found)
}

fn each_worktree(repo: &Repository) -> Result<Vec<Repository>, Error> {
    let mut repositories = vec![open_repository_directory(repo.commondir(), OPERATION)?];
    let mut opened = HashSet::new();
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        opened.insert(name.as_bytes().to_vec());
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        repositories.push(open_repository_from_worktree(&worktree, OPERATION)?);
    }
    for entry in directory_entries(&repo.commondir().join(WORKTREES_DIR))? {
        if opened.contains(entry.file_name().as_bytes()) {
            continue;
        }
        for state in WORKTREE_STATE {
            if is_present(&entry.path().join(state))? {
                return Err(refused(format!(
                    "{} is a damaged worktree whose state cannot be read; repair it or run git worktree prune",
                    entry.path().display()
                )));
            }
        }
    }
    Ok(repositories)
}

fn oid_byte_len(repo: &Repository) -> Result<usize, Error> {
    repository_oid_hex_len(repo)
        .map(|digits| digits / HEX_DIGITS_PER_BYTE)
        .map_err(|error| git_err(OPERATION, error))
}

fn read_u16_be(bytes: &[u8], offset: usize) -> Result<u16, Error> {
    let slice = bytes.get(offset..offset + 2).ok_or_else(|| refused(TRUNCATED))?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    let slice = bytes.get(offset..offset + 4).ok_or_else(|| refused(TRUNCATED))?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn find_nul(bytes: &[u8], from: usize) -> Result<usize, Error> {
    bytes
        .get(from..)
        .and_then(|slice| slice.iter().position(|&byte| byte == 0))
        .map(|position| position + from)
        .ok_or_else(|| refused("index entry name is not NUL-terminated"))
}

fn skip_index_entry(
    bytes: &[u8],
    cursor: usize,
    version: u32,
    oid_len: usize,
) -> Result<usize, Error> {
    let flags_offset = cursor + INDEX_FIXED_STAT_BYTES + oid_len;
    let flags = read_u16_be(bytes, flags_offset)?;
    let extended = version >= 3 && flags & INDEX_EXTENDED_FLAG != 0;
    let name_start =
        flags_offset + INDEX_FLAGS_BYTES + if extended { INDEX_EXTENDED_EXTRA_BYTES } else { 0 };
    if version >= 4 {
        let mut offset = name_start;
        loop {
            let byte = *bytes.get(offset).ok_or_else(|| refused(TRUNCATED))?;
            offset += 1;
            if byte & 0x80 == 0 {
                break;
            }
        }
        let nul = find_nul(bytes, offset)?;
        Ok(nul + 1)
    } else {
        let nul = find_nul(bytes, name_start)?;
        let name_len = nul - name_start;
        let base = name_start - cursor;
        let entry_len = (base + name_len + INDEX_PAD_ALIGN) & !(INDEX_PAD_ALIGN - 1);
        cursor.checked_add(entry_len).ok_or_else(|| refused("index entry size overflow"))
    }
}

fn parse_octal_mode(text: &str) -> Result<u32, Error> {
    u32::from_str_radix(text, 8).map_err(|_| refused(format!("REUC entry has invalid mode {text}")))
}

fn skip_nul_terminated(bytes: &[u8], cursor: usize) -> Result<usize, Error> {
    find_nul(bytes, cursor).map(|nul| nul + 1)
}

fn read_nul_terminated(bytes: &[u8], cursor: usize) -> Result<(&str, usize), Error> {
    let nul = find_nul(bytes, cursor)?;
    let text = std::str::from_utf8(&bytes[cursor..nul])
        .map_err(|_| refused("REUC entry field is not valid UTF-8"))?;
    Ok((text, nul + 1))
}

fn collect_reuc_oids(
    body: &[u8],
    oid_len: usize,
    rule: &ContentRule<'_>,
    roots: &mut IndexRoots,
) -> Result<(), Error> {
    let mut cursor = 0usize;
    while cursor < body.len() {
        let path = cursor..find_nul(body, cursor)?;
        cursor = path.end + 1;
        roots.undo_matches |= rule.matches_path(&body[path]);
        let mut stage_modes = [0u32; 3];
        for mode in &mut stage_modes {
            let (text, next) = read_nul_terminated(body, cursor)?;
            *mode = parse_octal_mode(text)?;
            cursor = next;
        }
        for mode in stage_modes {
            if mode == 0 {
                continue;
            }
            let end = cursor
                .checked_add(oid_len)
                .ok_or_else(|| refused("REUC extension size overflow"))?;
            let raw = body.get(cursor..end).ok_or_else(|| refused("REUC extension truncated"))?;
            roots.required.push(Oid::from_bytes(raw).map_err(|error| git_err(OPERATION, error))?);
            cursor = end;
        }
    }
    Ok(())
}

fn find_line_feed(bytes: &[u8], from: usize) -> Result<usize, Error> {
    bytes
        .get(from..)
        .and_then(|slice| slice.iter().position(|&byte| byte == b'\n'))
        .map(|position| position + from)
        .ok_or_else(|| refused("cache-tree entry is not newline-terminated"))
}

fn read_line_terminated(bytes: &[u8], cursor: usize) -> Result<(&str, usize), Error> {
    let newline = find_line_feed(bytes, cursor)?;
    let text = std::str::from_utf8(&bytes[cursor..newline])
        .map_err(|_| refused("cache-tree entry is not valid UTF-8"))?;
    Ok((text, newline + 1))
}

fn collect_cache_tree_oids(body: &[u8], oid_len: usize, oids: &mut Vec<Oid>) -> Result<(), Error> {
    let mut cursor = 0usize;
    let mut pending_siblings = vec![1usize];
    while let Some(top) = pending_siblings.last_mut() {
        if *top == 0 {
            pending_siblings.pop();
            continue;
        }
        *top -= 1;
        cursor = skip_nul_terminated(body, cursor)?;
        let (line, next) = read_line_terminated(body, cursor)?;
        let Some((count_text, subtree_text)) = line.split_once(COUNT_SEPARATOR) else {
            return Err(refused("cache-tree entry is missing the subtree count"));
        };
        cursor = next;
        let subtrees: usize = subtree_text.parse().map_err(|_| {
            refused(format!("cache-tree entry has invalid subtree count {subtree_text}"))
        })?;
        if count_text == CACHE_TREE_INVALID_COUNT {
            if subtrees > 0 {
                pending_siblings.push(subtrees);
            }
            continue;
        }
        let count: i64 = count_text
            .parse()
            .map_err(|_| refused(format!("cache-tree entry has invalid count {count_text}")))?;
        if count < 0 {
            return Err(refused(format!("cache-tree entry has invalid count {count_text}")));
        }
        let end = cursor
            .checked_add(oid_len)
            .ok_or_else(|| refused("cache-tree extension size overflow"))?;
        let raw = body.get(cursor..end).ok_or_else(|| refused("cache-tree extension truncated"))?;
        oids.push(Oid::from_bytes(raw).map_err(|error| git_err(OPERATION, error))?);
        cursor = end;
        if subtrees > 0 {
            pending_siblings.push(subtrees);
        }
    }
    Ok(())
}

#[derive(Default)]
struct IndexRoots {
    required: Vec<Oid>,
    cached: Vec<Oid>,
    entry_matches: bool,
    undo_matches: bool,
}

fn index_roots(repo: &Repository, rule: &ContentRule<'_>) -> Result<IndexRoots, Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    let mut roots = match index.path() {
        Some(path) => index_file_roots(path, oid_byte_len(repo)?, rule)?,
        None => IndexRoots::default(),
    };
    let gitlink = u32::from(FileMode::Commit);
    for entry in index.iter() {
        roots.entry_matches |= rule.matches_path(&entry.path);
        if entry.mode != gitlink {
            roots.required.push(entry.id);
        }
    }
    Ok(roots)
}

fn index_file_roots(
    path: &Path,
    oid_len: usize,
    rule: &ContentRule<'_>,
) -> Result<IndexRoots, Error> {
    let mut roots = IndexRoots::default();
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if is_absent(&error) => return Ok(roots),
        Err(error) => return Err(file_error(path, &error)),
    };
    if !bytes.starts_with(INDEX_SIGNATURE) {
        return Err(refused("index file has no DIRC signature"));
    }
    let version = read_u32_be(&bytes, INDEX_SIGNATURE.len())?;
    let entry_count = read_u32_be(&bytes, INDEX_HEADER_BYTES - WORD_BYTES)?;
    let sparse_directory = u32::from(FileMode::Tree);
    let mut cursor = INDEX_HEADER_BYTES;
    for _ in 0..entry_count {
        let next = skip_index_entry(&bytes, cursor, version, oid_len)?;
        if read_u32_be(&bytes, cursor + INDEX_MODE_OFFSET)? == sparse_directory {
            let start = cursor + INDEX_FIXED_STAT_BYTES;
            roots.required.push(read_oid(&bytes, start, oid_len)?);
        }
        cursor = next;
    }
    while cursor + EXTENSION_HEADER_BYTES + oid_len <= bytes.len() {
        let size = read_u32_be(&bytes, cursor + WORD_BYTES)? as usize;
        let start = cursor + EXTENSION_HEADER_BYTES;
        let end = start.checked_add(size).ok_or_else(|| refused(TRUNCATED))?;
        let body = bytes.get(start..end).ok_or_else(|| refused(TRUNCATED))?;
        if bytes[cursor..].starts_with(REUC_SIGNATURE) {
            collect_reuc_oids(body, oid_len, rule, &mut roots)?;
        }
        if bytes[cursor..].starts_with(CACHE_TREE_SIGNATURE) {
            collect_cache_tree_oids(body, oid_len, &mut roots.cached)?;
        }
        cursor = end;
    }
    Ok(roots)
}

fn read_oid(bytes: &[u8], start: usize, oid_len: usize) -> Result<Oid, Error> {
    let raw = start
        .checked_add(oid_len)
        .and_then(|end| bytes.get(start..end))
        .ok_or_else(|| refused(TRUNCATED))?;
    Oid::from_bytes(raw).map_err(|error| git_err(OPERATION, error))
}

#[derive(Default)]
pub(crate) struct Dropped {
    pub(crate) refs: HashSet<Vec<u8>>,
    pub(crate) reflogs: HashSet<Vec<u8>>,
    pub(crate) head_reflogs: bool,
    pub(crate) stash: Option<Oid>,
    pub(crate) other_backups: Vec<(Vec<u8>, Oid)>,
}

impl Dropped {
    fn drops_reflog(&self, name: &[u8], keeps_head_reflog: bool) -> bool {
        if name == HEAD.as_bytes() {
            return self.head_reflogs && !keeps_head_reflog;
        }
        self.refs.contains(name) || self.reflogs.contains(name)
    }
}

struct Unprotected {
    source: String,
    reflog: Option<PathBuf>,
    oids: Vec<Oid>,
}

#[derive(Default)]
struct Roots {
    protected: Vec<(String, Vec<Oid>)>,
    paused: Vec<(String, Vec<Oid>)>,
    unprotected: Vec<Unprotected>,
    matching: Vec<String>,
}

fn is_per_worktree(name: &[u8]) -> bool {
    PER_WORKTREE_REF_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

impl Roots {
    fn collect(
        repo: &Repository,
        dropped: &Dropped,
        rule: &ContentRule<'_>,
    ) -> Result<Self, Error> {
        let mut roots = Self::default();
        for worktree in &each_worktree(repo)? {
            let mut listed = roots.add_references(worktree, dropped)?;
            if !uses_reftable(worktree)? {
                roots.add_unlisted_references(worktree, &mut listed)?;
            }
            roots.add_worktree(worktree, rule)?;
            roots.add_pseudo_references(worktree)?;
            roots.add_reflogs(worktree, dropped, &listed, repo)?;
        }
        Ok(roots)
    }

    fn add_present(
        &mut self,
        repo: &Repository,
        source: String,
        mut oids: Vec<Oid>,
    ) -> Result<(), Error> {
        let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
        oids.retain(|oid| !oid.is_zero() && odb.exists(*oid));
        self.protected.push((source, oids));
        Ok(())
    }

    fn add_references(
        &mut self,
        worktree: &Repository,
        dropped: &Dropped,
    ) -> Result<HashSet<Vec<u8>>, Error> {
        let mut listed = HashSet::new();
        for reference in worktree.references().map_err(|error| git_err(OPERATION, error))? {
            let reference = reference.map_err(|error| git_err(OPERATION, error))?;
            let name = reference.name_bytes();
            let is_shared = !is_per_worktree(name);
            listed.insert(name.to_vec());
            if is_shared && (worktree.is_worktree() || dropped.refs.contains(name)) {
                continue;
            }
            self.add_reference(worktree, &reference)?;
        }
        Ok(listed)
    }

    fn add_reference(
        &mut self,
        worktree: &Repository,
        reference: &git2::Reference<'_>,
    ) -> Result<(), Error> {
        let name = reference.name_bytes();
        let mut source = String::from_utf8_lossy(name).into_owned();
        if is_per_worktree(name) {
            source = format!("{source} of {}", worktree.path().display());
        }
        if let Some(oid) = resolved_reference_target(reference)? {
            self.protected.push((source, vec![oid]));
        }
        if let Some(replaced) = name.strip_prefix(REPLACE_REF_PREFIX) {
            self.unprotected.push(Unprotected {
                source: format!("the object that {} replaces", String::from_utf8_lossy(name)),
                reflog: None,
                oids: hex_oid(worktree, replaced)?.into_iter().collect(),
            });
        }
        Ok(())
    }

    fn add_unlisted_references(
        &mut self,
        worktree: &Repository,
        listed: &mut HashSet<Vec<u8>>,
    ) -> Result<(), Error> {
        let gitdir = worktree.path();
        for path in files_below(&gitdir.join(REFS_DIR))? {
            let name = path.strip_prefix(gitdir).map_err(|error| refused(error.to_string()))?;
            let is_hidden =
                name.components().any(|part| part.as_os_str().as_bytes().starts_with(b"."));
            let name = name.as_os_str().as_bytes();
            if is_hidden
                || name.ends_with(LOCK_SUFFIX)
                || worktree.is_worktree() && !is_per_worktree(name)
            {
                continue;
            }
            let found = std::str::from_utf8(name)
                .map_err(|error| error.to_string())
                .and_then(|name| worktree.find_reference(name).map_err(|error| error.to_string()));
            let reference = match found {
                Ok(reference) => reference,
                Err(_) if !is_present(&path)? => continue,
                Err(detail) => {
                    return Err(refused(format!(
                        "the reference {} cannot be read ({detail}); repair or delete it and finalize again",
                        path.display()
                    )));
                }
            };
            if listed.insert(name.to_vec()) {
                self.add_reference(worktree, &reference)?;
            }
        }
        Ok(())
    }

    fn add_worktree(&mut self, worktree: &Repository, rule: &ContentRule<'_>) -> Result<(), Error> {
        let gitdir = worktree.path();
        let place = gitdir.display();
        match worktree.head() {
            Ok(head) => {
                let targets = head.target().into_iter().collect();
                self.protected.push((format!("HEAD of {place}"), targets));
            }
            Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {
            }
            Err(error) => return Err(git_err(OPERATION, error)),
        }
        let index = index_roots(worktree, rule)?;
        if index.entry_matches {
            self.matching.push(format!("the index of {place}"));
        }
        if index.undo_matches {
            self.matching.push(format!(
                "the resolve-undo entries in the index of {place}, which git update-index --clear-resolve-undo removes"
            ));
        }
        self.protected.push((format!("the index of {place}"), index.required));
        self.add_present(worktree, format!("the cached trees of {place}"), index.cached)?;
        for name in REBASE_ROOT_FILES {
            let path = gitdir.join(name);
            let oids = state_oids(worktree, &path)?;
            self.add_present(worktree, format!("the paused rebase in {}", path.display()), oids)?;
        }
        Ok(())
    }

    fn add_pseudo_references(&mut self, worktree: &Repository) -> Result<(), Error> {
        let gitdir = worktree.path();
        for name in OPERATION_PATHS {
            for path in files_below(&gitdir.join(name))? {
                let source = format!("the operation in progress in {}", path.display());
                self.paused.push((source, state_oids(worktree, &path)?));
            }
        }
        if uses_reftable(worktree)? {
            let is_pseudo_ref = |name: &str| !name.contains(char::is_lowercase);
            for name in OPERATION_PATHS.into_iter().filter(|name| is_pseudo_ref(name)) {
                match worktree.find_reference(name) {
                    Ok(reference) => self.paused.push((
                        format!("the operation in progress in {name} of {}", gitdir.display()),
                        reference.target().into_iter().collect(),
                    )),
                    Err(error) if error.code() == ErrorCode::NotFound => {}
                    Err(error) => return Err(git_err(OPERATION, error)),
                }
            }
        }
        for entry in directory_entries(gitdir)? {
            let name = entry.file_name();
            let is_disposable = name == AUTO_MERGE
                || name.as_bytes().ends_with(PSEUDO_REF_SUFFIX.as_bytes())
                    && !OPERATION_PATHS.iter().any(|operation| name == *operation);
            if is_disposable {
                let mut source = name.to_string_lossy().into_owned();
                if worktree.is_worktree() {
                    source = format!("{source} of {}", gitdir.display());
                }
                let oids = state_oids(worktree, &entry.path())?;
                self.unprotected.push(Unprotected { source, reflog: None, oids });
            }
        }
        Ok(())
    }

    fn add_reflogs(
        &mut self,
        worktree: &Repository,
        dropped: &Dropped,
        listed: &HashSet<Vec<u8>>,
        finalizing: &Repository,
    ) -> Result<(), Error> {
        let is_main = !worktree.is_worktree();
        let is_other_main = is_main && finalizing.is_worktree();
        let is_finalizing = identity(worktree.path())? == identity(finalizing.path())?;
        for Reflog { name, file, mut oids } in reflogs(worktree)? {
            let is_own = is_per_worktree(&name);
            if (is_finalizing || !is_own) && dropped.drops_reflog(&name, is_other_main) {
                continue;
            }
            if name == STASH {
                oids.retain(|oid| Some(*oid) != dropped.stash);
            }
            if name != HEAD.as_bytes() && !(listed.contains(&name) && (is_main || is_own)) {
                let source = format!("the reflog of {}", String::from_utf8_lossy(&name));
                self.unprotected.push(Unprotected { source, reflog: file, oids });
                continue;
            }
            let source = if is_other_main && name == HEAD.as_bytes() {
                MAIN_HEAD_REFLOG.to_owned()
            } else {
                let name = String::from_utf8_lossy(&name);
                format!("the reflog of {name} in {}", worktree.path().display())
            };
            self.add_present(worktree, source, oids)?;
        }
        Ok(())
    }
}

fn resolved_reference_target(reference: &git2::Reference<'_>) -> Result<Option<Oid>, Error> {
    if let Some(oid) = reference.target() {
        return Ok(Some(oid));
    }
    match reference.resolve() {
        Ok(resolved) => Ok(resolved.target()),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn remove_file_if_present(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(refused(error.to_string())),
    }
}

fn remove_dir_if_present(path: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(refused(error.to_string())),
    }
}

fn listed_alternates(objects: &Path) -> Result<Vec<PathBuf>, Error> {
    let path = objects.join(ALTERNATES_FILE);
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if is_absent(&error) => return Ok(Vec::new()),
        Err(error) => return Err(file_error(&path, &error)),
    };
    Ok(text
        .split(|byte| matches!(byte, b'\n' | b'\r'))
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
        .map(|line| objects.join(OsStr::from_bytes(line)))
        .collect())
}

fn alternate_closure(objects: &Path) -> Result<Vec<(PathBuf, Identity)>, Error> {
    let mut visited = HashSet::new();
    let mut found = Vec::new();
    let mut pending = listed_alternates(objects)?;
    while let Some(directory) = pending.pop() {
        if let Some(store) = identity(&directory)?
            && visited.insert(store)
        {
            pending.extend(listed_alternates(&directory)?);
            found.push((directory, store));
        }
    }
    Ok(found)
}

fn own_directories(objects: &Path) -> Result<HashSet<Identity>, Error> {
    let mut own: HashSet<Identity> = identity(objects)?.into_iter().collect();
    own.extend(identity(&objects.join(PACK_DIR))?);
    for entry in directory_entries(objects)? {
        if entry.file_name().len() == HEX_DIGITS_PER_BYTE {
            own.extend(identity(&entry.path())?);
        }
    }
    Ok(own)
}

struct ForeignStore {
    directory: PathBuf,
    packs: Vec<PackIndex>,
    loose: HashSet<Oid>,
}

impl ForeignStore {
    fn read(repo: &Repository, directory: PathBuf, own: &HashSet<Identity>) -> Result<Self, Error> {
        let id_bytes = oid_byte_len(repo)?;
        let mut packs = Vec::new();
        for entry in directory_entries(&directory.join(PACK_DIR))? {
            let path = entry.path();
            let index = path.with_extension(INDEX_EXTENSION);
            if path.extension().and_then(OsStr::to_str) != Some(PACK_EXTENSION)
                || !exists(&path)?
                || !exists(&index)?
            {
                continue;
            }
            let holder = canonical(&path)?;
            let holder = holder.parent().map(identity).transpose()?.flatten();
            if holder.is_some_and(|holder| !own.contains(&holder)) {
                packs.push(PackIndex::read(index, id_bytes)?);
            }
        }
        let loose = read_loose(repo, &directory, own)?
            .into_iter()
            .filter(|(_, file)| file.is_file && file.len > 0)
            .map(|(oid, _)| oid)
            .collect();
        Ok(Self { directory, packs, loose })
    }

    fn holds(&self, oid: Oid) -> bool {
        self.loose.contains(&oid) || self.packs.iter().any(|index| index.contains(oid))
    }
}

fn foreign_stores(repo: &Repository) -> Result<Vec<ForeignStore>, Error> {
    let objects = objects_directory(repo);
    let own = own_directories(&objects)?;
    alternate_closure(&objects)?
        .into_iter()
        .filter(|(_, store)| !own.contains(store))
        .map(|(directory, _)| ForeignStore::read(repo, directory, &own))
        .collect()
}

fn refuse_shared_objects(repo: &Repository) -> Result<(), Error> {
    let objects = canonical(&objects_directory(repo))?;
    if let Some(owner) = objects.parent()
        && identity(owner)? != identity(repo.commondir())?
        && exists(&owner.join(HEAD))?
    {
        return Err(refused(format!(
            "the objects folder is a link into {}, whose references are not known here",
            owner.display()
        )));
    }
    Ok(())
}

fn outermost_git_directory(commondir: &Path) -> Result<PathBuf, Error> {
    let commondir = canonical(commondir)?;
    let mut outermost = commondir.clone();
    for ancestor in commondir.ancestors().filter(|path| path.ends_with(MODULES_DIR)) {
        if let Some(parent) = ancestor.parent()
            && exists(&parent.join(HEAD))?
        {
            outermost = parent.to_path_buf();
        }
    }
    Ok(outermost)
}

fn submodule_git_directories(root: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut pending = vec![root.join(MODULES_DIR)];
    for worktree in directory_entries(&root.join(WORKTREES_DIR))? {
        pending.push(worktree.path().join(MODULES_DIR));
    }
    let mut found = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in directory_entries(&directory)? {
            let path = entry.path();
            if !entry.file_type().map_err(|error| file_error(&path, &error))?.is_dir() {
                continue;
            }
            if exists(&path.join(HEAD))? && exists(&path.join(OBJECTS_DIR))? {
                pending.push(path.join(MODULES_DIR));
                found.push(path);
            } else {
                pending.push(path);
            }
        }
    }
    Ok(found)
}

fn refuse_known_borrowers(repo: &Repository, foreign: &[ForeignStore]) -> Result<(), Error> {
    let own = identity(&objects_directory(repo))?;
    let root = outermost_git_directory(repo.commondir())?;
    let mut candidates = submodule_git_directories(&root)?;
    candidates.push(root);
    for store in foreign {
        if let Some(owner) = canonical(&store.directory)?.parent()
            && exists(&owner.join(HEAD))?
        {
            candidates.push(owner.to_path_buf());
        }
    }
    for candidate in candidates {
        let objects = candidate.join(OBJECTS_DIR);
        if identity(&objects)? != own
            && alternate_closure(&objects)?.iter().any(|(_, store)| Some(*store) == own)
        {
            return Err(refused(format!(
                "{} borrows objects from this repository and could lose them; run git repack -a -d there and remove its objects/info/alternates first",
                candidate.display()
            )));
        }
    }
    Ok(())
}

fn remove_stale_derived_indexes(repo: &Repository) -> Result<(), Error> {
    let objects = objects_directory(repo);
    for entry in directory_entries(&objects.join(PACK_DIR))? {
        let (name, path) = (entry.file_name(), entry.path());
        if !starts_with_any(&name, &[MULTI_PACK_INDEX_PREFIX])
            || name.as_bytes().ends_with(LOCK_SUFFIX)
        {
            continue;
        }
        if entry.file_type().map_err(|error| file_error(&path, &error))?.is_dir() {
            remove_dir_if_present(&path)?;
        } else {
            remove_file_if_present(&path)?;
        }
    }
    remove_file_if_present(&objects.join(COMMIT_GRAPH))?;
    remove_dir_if_present(&objects.join(COMMIT_GRAPH_CHAIN_DIR))
}

type Progress<'a> = &'a dyn Fn(usize, usize) -> Result<(), Error>;

struct Reached {
    objects: HashSet<Oid>,
    doomed: HashSet<Oid>,
    unchecked: Vec<(String, HashSet<Oid>)>,
    stale_reflogs: Vec<PathBuf>,
}

fn reach(
    repo: &Repository,
    dropped: &Dropped,
    rule: &ContentRule<'_>,
    has_promisor: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Reached, Error> {
    let shallow = shallow_boundaries(repo)?;
    let grafted = grafted_commits(repo)?;
    let partial_clone = has_promisor || is_partial_clone(repo)?;
    let mut roots = Roots::collect(repo, dropped, rule)?;
    if let Some(source) = roots.matching.first() {
        return Err(still_reachable(source));
    }
    let new_walker = || {
        let mut walker = Walker::with_partial_clone(repo, shallow.clone(), partial_clone);
        walker.grafted.clone_from(&grafted);
        walker
    };
    let mut walker = new_walker();
    for oid in roots.protected.iter().flat_map(|(_, oids)| oids) {
        walker.enqueue(*oid)?;
    }
    walker.drain(checkpoint)?;
    let mut tainted = HashSet::new();
    for (step, commit) in walker.commits.iter().enumerate() {
        if (step + 1).is_multiple_of(CHECKPOINT_STRIDE) {
            checkpoint()?;
        }
        if rule.examine(*commit, ObjectType::Commit)? {
            tainted.insert(*commit);
        }
    }
    if !tainted.is_empty() || rule.blobs().iter().any(|oid| walker.reachable.contains(oid)) {
        let mut fresh = new_walker();
        fresh.tainted = tainted;
        for commit in walker.commits.intersection(&grafted) {
            roots
                .protected
                .insert(0, (GRAFTED_PARENT.to_owned(), recorded_parents(repo, *commit)?));
        }
        return Err(holder_of(&roots, rule, fresh, checkpoint)?);
    }
    for (_, oid) in &dropped.other_backups {
        walker.enqueue(*oid)?;
    }
    walker.drain(checkpoint)?;
    let purged: HashSet<Oid> = rule.blobs().difference(&walker.reachable).copied().collect();
    for (source, oids) in &roots.paused {
        for oid in oids {
            if matches!(walker.adopt(*oid, &purged, rule, checkpoint)?, Adoption::Tainted) {
                return Err(still_reachable(source));
            }
        }
    }
    roots.unprotected.push(Unprotected {
        source: SHALLOW_FILE.to_owned(),
        reflog: None,
        oids: shallow.iter().copied().collect(),
    });
    walker.adopts_only_known_blobs = rule.blind_spot().is_some();
    let mut unchecked = Vec::new();
    let mut stale_reflogs = Vec::new();
    for Unprotected { source, reflog, oids } in roots.unprotected {
        let mut is_tainted = false;
        for oid in oids {
            match (walker.adopt(oid, &purged, rule, checkpoint)?, &reflog, rule.blind_spot()) {
                (Adoption::Tainted, ..) => is_tainted = true,
                (Adoption::Unexamined, Some(file), Some(reason)) => {
                    return Err(refused(format!(
                        "{} {UNEXAMINED_REFLOG}, because {reason}; {UNEXAMINED_REFLOG_REMEDY}",
                        file.display()
                    )));
                }
                (Adoption::Unexamined | Adoption::Adopted | Adoption::Incomplete, ..) => {}
            }
        }
        stale_reflogs.extend(reflog.filter(|_| is_tainted));
        unchecked.push((source, std::mem::take(&mut walker.unexamined)));
    }
    let doomed: HashSet<Oid> = purged
        .into_iter()
        .chain(rule.versions())
        .filter(|oid| !walker.reachable.contains(oid))
        .collect();
    for (_, blobs) in &mut unchecked {
        blobs.retain(|oid| !doomed.contains(oid));
    }
    Ok(Reached { objects: walker.reachable, doomed, unchecked, stale_reflogs })
}

fn still_reachable(source: &str) -> Error {
    refused(format!("purged content remains reachable from {source}"))
}

fn holder_of(
    roots: &Roots,
    rule: &ContentRule<'_>,
    mut walker: Walker<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Error, Error> {
    for (source, oids) in &roots.protected {
        for oid in oids {
            if matches!(walker.adopt(*oid, rule.blobs(), rule, checkpoint)?, Adoption::Tainted) {
                return Ok(still_reachable(source));
            }
        }
    }
    Ok(refused(CHANGED))
}

pub(crate) struct RepackPlan<'repo> {
    repo: &'repo Repository,
    rule: &'repo ContentRule<'repo>,
    reached: Reached,
    kept_backups: Dropped,
    packs: Packs,
    written: Vec<PackIndex>,
    foreign: Vec<ForeignStore>,
    loose: Vec<(Oid, FileSnapshot)>,
    leftovers: Vec<Leftover>,
    walked: usize,
    quarantine: TempDir,
    _lock: TempPath,
}

pub(crate) fn plan<'repo>(
    repo: &'repo Repository,
    dropped: &Dropped,
    rule: &'repo ContentRule<'repo>,
    progress: Progress<'_>,
) -> Result<RepackPlan<'repo>, Error> {
    refuse_precious_objects(repo)?;
    let objects = objects_directory(repo);
    refuse_running_writer(&objects.join(MAINTENANCE_LOCK))?;
    for worktree in &each_worktree(repo)? {
        refuse_running_writer(&worktree.path().join(INDEX_LOCK))?;
    }
    refuse_shared_objects(repo)?;
    let foreign = foreign_stores(repo)?;
    refuse_known_borrowers(repo, &foreign)?;
    let lock = claim_gc_lock(repo.commondir())?;
    let leftovers = read_leftovers(repo)?;
    refuse_leftovers_in_use(&leftovers)?;
    let packs = read_packs(repo)?;
    let loose = read_loose(repo, &objects, &HashSet::new())?;
    let stored = packs.objects + loose.len();
    let walked = Cell::new(0);
    let tick = || {
        walked.set(walked.get() + CHECKPOINT_STRIDE);
        progress(walked.get(), stored.max(walked.get()))
    };
    let reached = reach(repo, dropped, rule, packs.has_promisor(), &tick)?;
    let kept_backups = Dropped {
        refs: dropped.other_backups.iter().map(|(name, _)| name.clone()).collect(),
        other_backups: dropped.other_backups.clone(),
        ..Dropped::default()
    };
    let directory = objects.join(PACK_DIR);
    fs::create_dir_all(&directory).map_err(|error| file_error(&directory, &error))?;
    let plan = RepackPlan {
        repo,
        rule,
        reached,
        kept_backups,
        packs,
        written: Vec::new(),
        foreign,
        loose,
        leftovers,
        walked: walked.get(),
        quarantine: owned_quarantine(&directory, QUARANTINE_PREFIX)?,
        _lock: lock,
    };
    plan.refuse_retained_purged_objects()?;
    Ok(plan)
}

impl RepackPlan<'_> {
    fn refuse_retained_purged_objects(&self) -> Result<(), Error> {
        for oid in &self.reached.doomed {
            if let Some((index, reason)) =
                self.packs.retained.iter().find(|(index, _)| index.contains(*oid))
            {
                let pack = index.path.with_extension(PACK_EXTENSION);
                return Err(refused(format!(
                    "purged object {oid} is in {}, {reason}",
                    pack.display()
                )));
            }
            if let Some(store) = self.foreign.iter().find(|store| store.holds(*oid)) {
                return Err(refused(format!(
                    "purged object {oid} is in the alternate object store {}, which belongs to another repository; purge it there first",
                    store.directory.display()
                )));
            }
        }
        Ok(())
    }

    fn kept_unchecked(&self) -> Vec<String> {
        let mut places: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for (source, blobs) in &self.reached.unchecked {
            let packs = self
                .packs
                .retained
                .iter()
                .filter(|(index, _)| blobs.iter().any(|oid| index.contains(*oid)))
                .map(|(index, reason)| {
                    let pack = index.path.with_extension(PACK_EXTENSION);
                    let why = if *reason == PROMISOR_REASON { PROMISOR_PLACE } else { KEPT_PLACE };
                    format!("{}, {why}", pack.display())
                });
            let stores =
                self.foreign.iter().filter(|store| blobs.iter().any(|oid| store.holds(*oid))).map(
                    |store| {
                        format!(
                            "the alternate object store {}, which belongs to another repository",
                            store.directory.display()
                        )
                    },
                );
            for place in packs.chain(stores) {
                let sources = places.entry(place).or_default();
                if !sources.contains(&source.as_str()) {
                    sources.push(source);
                }
            }
        }
        places
            .into_iter()
            .map(|(place, sources)| {
                format!(
                    "{}: content that could not be checked stays in {place}",
                    sources.join(", ")
                )
            })
            .collect()
    }

    pub(crate) fn stale_reflogs(&self) -> Vec<String> {
        self.reached.stale_reflogs.iter().map(|path| path.display().to_string()).collect()
    }

    fn is_packed(&self, oid: Oid) -> bool {
        self.written
            .iter()
            .chain(self.packs.retained.iter().map(|(index, _)| index))
            .any(|index| index.contains(oid))
    }

    fn keeps_loose(&self, oid: Oid) -> bool {
        self.reached.objects.contains(&oid) && !self.is_packed(oid)
    }

    pub(crate) fn write_pack(&mut self, progress: Progress<'_>) -> Result<(), Error> {
        let mut unpacked: Vec<Oid> = self
            .reached
            .objects
            .iter()
            .copied()
            .filter(|oid| {
                !self.is_packed(*oid) && !self.foreign.iter().any(|store| store.holds(*oid))
            })
            .collect();
        let total = self.walked + unpacked.len();
        if !unpacked.is_empty() {
            unpacked.sort_unstable();
            let directory = self.quarantine.path();
            let name = build_pack(self.repo.commondir(), directory, &unpacked, &|packed| {
                progress(self.walked + packed.min(unpacked.len()), total)
            })?;
            let pack = directory.join(format!("{PACK_NAME_PREFIX}{name}.{PACK_EXTENSION}"));
            settle_pack(self.repo, &pack)?;
            self.written.push(verified_pack(self.repo, &pack)?);
        }
        self.refuse_lost_objects()?;
        if unpacked.is_empty() { Ok(()) } else { progress(total, total) }
    }

    fn refuse_lost_objects(&self) -> Result<(), Error> {
        let objects = objects_directory(self.repo);
        let id_bytes = oid_byte_len(self.repo)?;
        let leaving: HashSet<&Path> =
            self.packs.replaced.iter().map(|pack| pack.path.as_path()).collect();
        let mut staying = Vec::new();
        for entry in directory_entries(&objects.join(PACK_DIR))? {
            let path = entry.path();
            let index = path.with_extension(INDEX_EXTENSION);
            if path.extension().and_then(OsStr::to_str) == Some(PACK_EXTENSION)
                && !leaving.contains(path.as_path())
                && exists(&index)?
            {
                staying.push(PackIndex::read(index, id_bytes)?);
            }
        }
        let leaving: HashSet<Oid> =
            self.loose.iter().map(|(oid, _)| *oid).filter(|oid| !self.keeps_loose(*oid)).collect();
        let loose: HashSet<Oid> = read_loose(self.repo, &objects, &HashSet::new())?
            .into_iter()
            .filter(|(oid, file)| file.len > 0 && !leaving.contains(oid))
            .map(|(oid, _)| oid)
            .collect();
        let foreign = foreign_stores(self.repo)?;
        for store in &foreign {
            let own = self
                .quarantine
                .path()
                .file_name()
                .map(|name| exists(&store.directory.join(PACK_DIR).join(name)));
            if own.transpose()? == Some(true) {
                return Err(refused(format!(
                    "the alternate object store {} is this repository's own objects folder under another name",
                    store.directory.display()
                )));
            }
        }
        let is_held = |oid: Oid| {
            self.written.iter().chain(&staying).any(|index| index.contains(oid))
                || loose.contains(&oid)
                || foreign.iter().any(|store| store.holds(oid))
        };
        match self.reached.objects.iter().find(|oid| !is_held(**oid)) {
            None => Ok(()),
            Some(lost) => Err(refused(format!(
                "object {lost} is still needed but would be left in no pack, loose file or alternate object store; no object was removed"
            ))),
        }
    }

    pub(crate) fn execute(mut self) -> Result<PurgeFinalized, Error> {
        let has_promisor = self.packs.has_promisor();
        let mut reached =
            reach(self.repo, &self.kept_backups, self.rule, has_promisor, &|| Ok(()))?;
        reached.objects.extend(&self.reached.objects);
        self.reached = reached;
        self.write_pack(&|_, _| Ok(()))?;
        self.install_packs()?;
        remove_stale_derived_indexes(self.repo)?;
        for reflog in &self.reached.stale_reflogs {
            remove_file_if_present(reflog)?;
        }
        self.delete_replaced_packs()?;
        self.delete_loose()?;
        self.leftovers.iter().try_for_each(Leftover::remove)?;
        self.require_purged_objects_gone()?;
        let finalized = PurgeFinalized {
            removed_reflogs: self.stale_reflogs(),
            kept_unchecked: self.kept_unchecked(),
        };
        let quarantine = self.quarantine.path().to_path_buf();
        self.quarantine.close().map_err(|error| file_error(&quarantine, &error))?;
        refuse_leftovers_in_use(&read_leftovers(self.repo)?)?;
        Ok(finalized)
    }

    fn install_packs(&mut self) -> Result<(), Error> {
        let directory = objects_directory(self.repo).join(PACK_DIR);
        for index in &mut self.written {
            let Some(name) = index.path.file_name() else {
                return Err(refused(WRITER_STOPPED));
            };
            let installed = directory.join(name);
            for extension in [INDEX_EXTENSION, PACK_EXTENSION] {
                let target = installed.with_extension(extension);
                fs::rename(index.path.with_extension(extension), &target)
                    .map_err(|error| file_error(&target, &error))?;
            }
            index.path = installed;
        }
        sync_path(&directory)
    }

    fn delete_replaced_packs(&self) -> Result<(), Error> {
        for pack in &self.packs.replaced {
            let index = pack.path.with_extension(INDEX_EXTENSION);
            if self.written.iter().any(|written| written.path == index)
                || exists(&pack.path.with_extension(KEEP_EXTENSION))?
                || !pack.is_unchanged()?
            {
                continue;
            }
            for extension in PACK_SIBLING_EXTENSIONS {
                remove_file_if_present(&pack.path.with_extension(extension))?;
            }
        }
        Ok(())
    }

    fn delete_loose(&self) -> Result<(), Error> {
        for (oid, file) in &self.loose {
            if !self.keeps_loose(*oid) && file.is_unchanged()? {
                remove_file_if_present(&file.path)?;
            }
        }
        Ok(())
    }

    fn require_purged_objects_gone(&self) -> Result<(), Error> {
        let odb = Odb::open_ext(&objects_directory(self.repo), self.repo.object_format())
            .map_err(|error| git_err(OPERATION, error))?;
        let remaining: Vec<&Oid> = self
            .reached
            .doomed
            .iter()
            .filter(|oid| odb.exists_ext(**oid, OdbLookupFlags::NO_REFRESH))
            .collect();
        match remaining.first() {
            None => Ok(()),
            Some(first) => Err(refused(format!(
                "{} purged object(s) are still in the object database, starting with {first}; another program wrote there while finalize ran, run finalize again",
                remaining.len()
            ))),
        }
    }
}

fn build_pack(
    commondir: &Path,
    directory: &Path,
    objects: &[Oid],
    report: &dyn Fn(usize) -> Result<(), Error>,
) -> Result<String, Error> {
    let (stopped, packed) = (AtomicBool::new(false), AtomicUsize::new(0));
    let (sender, receiver) = mpsc::channel();
    std::thread::scope(|scope| {
        let (stopped, packed) = (&stopped, &packed);
        scope.spawn(move || {
            sender.send(pack_objects(commondir, directory, objects, (stopped, packed)))
        });
        loop {
            match receiver.recv_timeout(PACK_POLL) {
                Ok(written) => return written,
                Err(RecvTimeoutError::Disconnected) => return Err(refused(WRITER_STOPPED)),
                Err(RecvTimeoutError::Timeout) => {
                    if let Err(error) = report(packed.load(Relaxed)) {
                        stopped.store(true, Relaxed);
                        return Err(error);
                    }
                }
            }
        }
    })
}

fn pack_objects(
    commondir: &Path,
    directory: &Path,
    objects: &[Oid],
    (stopped, packed): (&AtomicBool, &AtomicUsize),
) -> Result<String, Error> {
    let repo = open_repository_directory(commondir, OPERATION)?;
    let mut builder = repo.packbuilder().map_err(|error| git_err(OPERATION, error))?;
    builder.set_threads(PACKBUILDER_AUTO_THREADS);
    builder
        .set_progress_callback(move |stage, done, _| {
            if stage == PackBuilderStage::Deltafication {
                packed.fetch_max(done as usize, Relaxed);
            }
            !stopped.load(Relaxed)
        })
        .map_err(|error| git_err(OPERATION, error))?;
    for oid in objects {
        builder.insert_object(*oid, None).map_err(|error| git_err(OPERATION, error))?;
    }
    builder.write(directory, 0).map_err(|error| git_err(OPERATION, error))?;
    if builder.written() != objects.len() {
        return Err(refused("the new pack does not hold every reachable object"));
    }
    match builder.name().map_err(|error| git_err(OPERATION, error))? {
        Some(name) => Ok(name.to_owned()),
        None => Err(refused("the new pack has no name")),
    }
}

pub(crate) fn settle_pack(repo: &Repository, pack: &Path) -> Result<(), Error> {
    for extension in [PACK_EXTENSION, INDEX_EXTENSION] {
        let path = pack.with_extension(extension);
        share_file(repo, &path)?;
        sync_path(&path)?;
    }
    Ok(())
}

pub(crate) fn sync_path(path: &Path) -> Result<(), Error> {
    fs::File::open(path).and_then(|file| sync_file(&file)).map_err(|error| file_error(path, &error))
}

fn share_file(repo: &Repository, path: &Path) -> Result<(), Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let Some(shared) = optional_config(config.get_string(SHARED_REPOSITORY), OPERATION)? else {
        return Ok(());
    };
    let current =
        fs::metadata(path).map_err(|error| file_error(path, &error))?.permissions().mode();
    let mode = match shared.to_ascii_lowercase().as_str() {
        "umask" | "false" | "no" | "off" | "0" | "" => return Ok(()),
        "group" | "true" | "yes" | "on" | "1" => current & READ_BITS | GROUP_READ_BITS,
        "all" | "world" | "everybody" | "2" => READ_BITS,
        octal => match u32::from_str_radix(octal, 8) {
            Ok(mode) if mode & OWNER_BITS == OWNER_BITS => mode & READ_BITS,
            Ok(_) | Err(_) => {
                return Err(refused(format!("{SHARED_REPOSITORY} has the invalid value {shared}")));
            }
        },
    };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| file_error(path, &error))
}
