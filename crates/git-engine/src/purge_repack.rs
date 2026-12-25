use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, OsStr};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, SystemTime};

use git2::{
    ErrorCode, FileMode, ObjectType, Odb, OdbLookupFlags, Oid, PackBuilderStage, Repository,
};
use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};
use shared_errors::Error;
use tempfile::TempPath;

use crate::atomic_write::sync_file;
use crate::git_environment::optional_config;
use crate::repository::{git_err, open_repository_directory, open_repository_from_worktree};
use crate::validation::{is_absent, parse_repository_oid, repository_oid_hex_len};

const OPERATION: &str = "purge_repack";
const OBJECTS_DIR: &str = "objects";
const PACK_DIR: &str = "pack";
const MULTI_PACK_INDEX: &str = "pack/multi-pack-index";
const MULTI_PACK_INDEX_DIR: &str = "pack/multi-pack-index.d";
const MULTI_PACK_INDEX_SIDECAR_EXTENSIONS: [&str; 2] = ["bitmap", "rev"];
const COMMIT_GRAPH: &str = "info/commit-graph";
const COMMIT_GRAPH_CHAIN_DIR: &str = "info/commit-graphs";
const SHALLOW_FILE: &str = "shallow";
const GRAFTS_FILE: &str = "info/grafts";
const GRAFTS_COMMENT: char = '#';
const GC_LOCK_FILE: &str = "gc.pid";
const GC_LOCK_FILE_LOCK: &str = "gc.pid.lock";
const GC_LOCK_STALE_AFTER: Duration = Duration::from_secs(12 * 60 * 60);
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
const STATE_PATHS: [&str; 11] = [
    "MERGE_HEAD",
    "FETCH_HEAD",
    "ORIG_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "AUTO_MERGE",
    "MERGE_AUTOSTASH",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
];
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
const REPLACE_REF_PREFIX: &[u8] = b"refs/replace/";
const PARENT_HEADER: &[u8] = b"parent ";
const COUNT_SEPARATOR: char = ' ';
const ALTERNATES_FILE: &str = "info/alternates";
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
    let hostname = local_hostname()?;
    write!(file, "{}{GC_LOCK_FIELD_SEPARATOR}{hostname}", std::process::id())
        .and_then(|()| file.sync_all())
        .map_err(|error| file_error(&pending, &error))?;
    if gc_is_running(&path)? {
        return Err(refused(format!("another repack or gc already holds {}", path.display())));
    }
    claimed.persist(&path).map_err(|error| file_error(&path, &error.error))?;
    TempPath::try_from_path(&path).map_err(|error| file_error(&path, &error))
}

fn gc_is_running(path: &Path) -> Result<bool, Error> {
    let modified = match fs::metadata(path).and_then(|metadata| metadata.modified()) {
        Ok(modified) => modified,
        Err(error) if is_absent(&error) => return Ok(false),
        Err(error) => return Err(file_error(path, &error)),
    };
    let is_old = SystemTime::now()
        .checked_sub(GC_LOCK_STALE_AFTER)
        .is_some_and(|oldest_live| modified <= oldest_live);
    Ok(!is_old && lock_owner_lives(path)? == Some(true))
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

struct FileSnapshot {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
}

impl FileSnapshot {
    fn of(path: PathBuf) -> Result<Self, Error> {
        let metadata = fs::symlink_metadata(&path).map_err(|error| file_error(&path, &error))?;
        let modified = metadata.modified().map_err(|error| file_error(&path, &error))?;
        Ok(Self { path, modified, len: metadata.len() })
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

#[derive(Default)]
struct Packs {
    replaced: Vec<FileSnapshot>,
    retained: Vec<(PackIndex, &'static str)>,
    objects: usize,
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

fn read_loose(repo: &Repository) -> Result<Vec<(Oid, FileSnapshot)>, Error> {
    let mut found = Vec::new();
    for shard in directory_entries(&objects_directory(repo))? {
        let shard_name = shard.file_name();
        if shard_name.len() != HEX_DIGITS_PER_BYTE {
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

fn hex_oid(repo: &Repository, field: &[u8]) -> Result<Option<Oid>, Error> {
    let width = repository_oid_hex_len(repo).map_err(|error| git_err(OPERATION, error))?;
    if field.len() != width || !field.iter().all(u8::is_ascii_hexdigit) {
        return Ok(None);
    }
    let text = std::str::from_utf8(field).map_err(|error| refused(error.to_string()))?;
    parse_repository_oid(repo, text).map(Some).map_err(|error| git_err(OPERATION, error))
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
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let mut reached_from = HashMap::from([(root, None)]);
        let mut found = Vec::new();
        let mut pending = vec![root];
        while let Some(oid) = pending.pop() {
            if self.reachable.contains(&oid) {
                continue;
            }
            let lookup = if forbidden.contains(&oid) || self.tainted.contains(&oid) {
                Lookup::Missing
            } else {
                self.lookup(oid)?
            };
            let kind = match lookup {
                Lookup::Found(kind) => kind,
                Lookup::Optional => continue,
                Lookup::Missing => {
                    let mut next = Some(oid);
                    while let Some(oid) = next {
                        self.tainted.insert(oid);
                        next = reached_from.get(&oid).copied().flatten();
                    }
                    return Ok(false);
                }
            };
            found.push((oid, kind));
            for link in self.links(oid, kind)? {
                if let Entry::Vacant(entry) = reached_from.entry(link) {
                    entry.insert(Some(oid));
                    pending.push(link);
                }
            }
            self.tick(checkpoint)?;
        }
        for (oid, kind) in found {
            self.reachable.insert(oid);
            if kind == ObjectType::Commit {
                self.commits.insert(oid);
            }
        }
        Ok(true)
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
            links.extend(recorded_parents(self.repo, oid)?);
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
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let file_type = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata.file_type(),
            Err(error) if is_absent(&error) => continue,
            Err(error) => return Err(file_error(&path, &error)),
        };
        if file_type.is_dir() {
            pending.extend(directory_entries(&path)?.iter().map(fs::DirEntry::path));
        } else if file_type.is_file() {
            found.push(path);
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

type ReflogObjects = (Vec<u8>, Vec<Oid>);

fn reflogs(repo: &Repository) -> Result<Vec<ReflogObjects>, Error> {
    if uses_reftable(repo)? {
        return reftable_reflogs(repo);
    }
    let root = repo.path().join(REFLOGS_DIR);
    files_below(&root)?
        .iter()
        .map(|path| {
            let name = path.strip_prefix(&root).map_err(|error| refused(error.to_string()))?;
            Ok((name.as_os_str().as_bytes().to_vec(), reflog_file_oids(repo, path)?))
        })
        .collect()
}

fn reftable_reflogs(repo: &Repository) -> Result<Vec<ReflogObjects>, Error> {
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
                found.push((name.into_bytes(), oids));
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    Ok(found)
}

fn each_worktree(repo: &Repository) -> Result<Vec<Repository>, Error> {
    let mut repositories = vec![open_repository_directory(repo.commondir(), OPERATION)?];
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        repositories.push(open_repository_from_worktree(&worktree, OPERATION)?);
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

fn collect_reuc_oids(body: &[u8], oid_len: usize, oids: &mut Vec<Oid>) -> Result<(), Error> {
    let mut cursor = 0usize;
    while cursor < body.len() {
        cursor = skip_nul_terminated(body, cursor)?;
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
            oids.push(Oid::from_bytes(raw).map_err(|error| git_err(OPERATION, error))?);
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
}

fn index_roots(repo: &Repository) -> Result<IndexRoots, Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    let mut roots = match index.path() {
        Some(path) => index_file_roots(path, oid_byte_len(repo)?)?,
        None => IndexRoots::default(),
    };
    let gitlink = u32::from(FileMode::Commit);
    roots.required.extend(index.iter().filter(|entry| entry.mode != gitlink).map(|entry| entry.id));
    Ok(roots)
}

fn index_file_roots(path: &Path, oid_len: usize) -> Result<IndexRoots, Error> {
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
            collect_reuc_oids(body, oid_len, &mut roots.required)?;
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
    pub(crate) other_backups: Vec<Oid>,
}

impl Dropped {
    fn drops_reflog(&self, name: &[u8], keeps_head_reflog: bool) -> bool {
        if name == HEAD.as_bytes() {
            return self.head_reflogs && !keeps_head_reflog;
        }
        self.refs.contains(name) || self.reflogs.contains(name)
    }
}

#[derive(Default)]
struct Roots {
    references: HashSet<Vec<u8>>,
    protected: Vec<(String, Vec<Oid>)>,
    unprotected: Vec<Oid>,
}

impl Roots {
    fn collect(repo: &Repository, dropped: &Dropped) -> Result<Self, Error> {
        let mut roots = Self::default();
        roots.add_references(repo, dropped)?;
        for worktree in &each_worktree(repo)? {
            roots.add_worktree(worktree)?;
            roots.add_reflogs(worktree, dropped, repo.is_worktree())?;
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

    fn add_references(&mut self, repo: &Repository, dropped: &Dropped) -> Result<(), Error> {
        for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
            let reference = reference.map_err(|error| git_err(OPERATION, error))?;
            let name = reference.name_bytes();
            if dropped.refs.contains(name) {
                continue;
            }
            self.references.insert(name.to_vec());
            if let Some(oid) = resolved_reference_target(&reference)? {
                self.protected.push((String::from_utf8_lossy(name).into_owned(), vec![oid]));
            }
            if let Some(replaced) = name.strip_prefix(REPLACE_REF_PREFIX) {
                self.unprotected.extend(hex_oid(repo, replaced)?);
            }
        }
        Ok(())
    }

    fn add_worktree(&mut self, worktree: &Repository) -> Result<(), Error> {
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
        let index = index_roots(worktree)?;
        self.protected.push((format!("the index of {place}"), index.required));
        self.add_present(worktree, format!("the cached trees of {place}"), index.cached)?;
        for name in REBASE_ROOT_FILES {
            let path = gitdir.join(name);
            let oids = state_oids(worktree, &path)?;
            self.add_present(worktree, format!("the paused rebase in {}", path.display()), oids)?;
        }
        for name in STATE_PATHS {
            for path in files_below(&gitdir.join(name))? {
                self.unprotected.extend(state_oids(worktree, &path)?);
            }
        }
        Ok(())
    }

    fn add_reflogs(
        &mut self,
        worktree: &Repository,
        dropped: &Dropped,
        finalizes_from_linked: bool,
    ) -> Result<(), Error> {
        let is_main = !worktree.is_worktree();
        let is_other_main = is_main && finalizes_from_linked;
        for (name, mut oids) in reflogs(worktree)? {
            if dropped.drops_reflog(&name, is_other_main) {
                continue;
            }
            if name == STASH {
                oids.retain(|oid| Some(*oid) != dropped.stash);
            }
            if name != HEAD.as_bytes() && !(is_main && self.references.contains(&name)) {
                self.unprotected.extend(oids);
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

fn alternate_object_directories(repo: &Repository) -> Result<Vec<PathBuf>, Error> {
    let objects_dir = repo.commondir().join(OBJECTS_DIR);
    let path = objects_dir.join(ALTERNATES_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(refused(error.to_string())),
    };
    let mut directories = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let candidate = Path::new(line);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            objects_dir.join(candidate)
        };
        directories.push(resolved);
    }
    Ok(directories)
}

fn remove_stale_derived_indexes(repo: &Repository) -> Result<(), Error> {
    let objects = repo.commondir().join(OBJECTS_DIR);
    for relative in [MULTI_PACK_INDEX, COMMIT_GRAPH] {
        remove_file_if_present(&objects.join(relative))?;
    }
    for extension in MULTI_PACK_INDEX_SIDECAR_EXTENSIONS {
        remove_file_if_present(&objects.join(format!("{MULTI_PACK_INDEX}.{extension}")))?;
    }
    remove_dir_if_present(&objects.join(COMMIT_GRAPH_CHAIN_DIR))?;
    remove_dir_if_present(&objects.join(MULTI_PACK_INDEX_DIR))?;
    Ok(())
}

type Progress<'a> = &'a dyn Fn(usize, usize) -> Result<(), Error>;

pub(crate) struct RepackPlan<'repo> {
    repo: &'repo Repository,
    walker: Walker<'repo>,
    doomed: HashSet<Oid>,
    packs: Packs,
    written: Vec<PackIndex>,
    alternates: Vec<(PathBuf, Odb<'static>)>,
    loose: Vec<(Oid, FileSnapshot)>,
    walked: usize,
    _lock: TempPath,
}

pub(crate) fn plan<'repo>(
    repo: &'repo Repository,
    dropped: &Dropped,
    purged: &HashSet<Oid>,
    progress: Progress<'_>,
) -> Result<RepackPlan<'repo>, Error> {
    refuse_precious_objects(repo)?;
    let lock = claim_gc_lock(repo.commondir())?;
    let packs = read_packs(repo)?;
    let loose = read_loose(repo)?;
    let shallow = shallow_boundaries(repo)?;
    let grafted = grafted_commits(repo)?;
    let partial_clone = is_partial_clone(repo)?
        || packs.retained.iter().any(|(_, reason)| *reason == PROMISOR_REASON);
    let new_walker = || {
        let mut walker = Walker::with_partial_clone(repo, shallow.clone(), partial_clone);
        walker.grafted.clone_from(&grafted);
        walker
    };
    let stored = packs.objects + loose.len();
    let walked = Cell::new(0);
    let tick = || {
        walked.set(walked.get() + CHECKPOINT_STRIDE);
        progress(walked.get(), stored.max(walked.get()))
    };
    let roots = Roots::collect(repo, dropped)?;
    let mut walker = new_walker();
    for oid in roots.protected.iter().flat_map(|(_, oids)| oids) {
        walker.enqueue(*oid)?;
    }
    walker.drain(&tick)?;
    if purged.iter().any(|oid| walker.reachable.contains(oid)) {
        return Err(holder_of(&roots, purged, new_walker(), &tick)?);
    }
    for oid in &dropped.other_backups {
        walker.enqueue(*oid)?;
    }
    walker.drain(&tick)?;
    let doomed: HashSet<Oid> = purged.difference(&walker.reachable).copied().collect();
    for oid in &roots.unprotected {
        walker.adopt(*oid, &doomed, &tick)?;
    }
    let plan = RepackPlan {
        repo,
        walker,
        doomed,
        packs,
        written: Vec::new(),
        alternates: open_alternates(repo)?,
        loose,
        walked: walked.get(),
        _lock: lock,
    };
    plan.refuse_retained_purged_objects()?;
    Ok(plan)
}

fn holder_of(
    roots: &Roots,
    purged: &HashSet<Oid>,
    mut walker: Walker<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Error, Error> {
    for (source, oids) in &roots.protected {
        for oid in oids {
            if !walker.adopt(*oid, purged, checkpoint)? {
                return Ok(refused(format!("purged content remains reachable from {source}")));
            }
        }
    }
    Ok(refused(CHANGED))
}

fn open_alternates(repo: &Repository) -> Result<Vec<(PathBuf, Odb<'static>)>, Error> {
    let format = repo.object_format();
    alternate_object_directories(repo)?
        .into_iter()
        .map(|directory| {
            let odb =
                Odb::open_ext(&directory, format).map_err(|error| git_err(OPERATION, error))?;
            Ok((directory, odb))
        })
        .collect()
}

impl RepackPlan<'_> {
    fn refuse_retained_purged_objects(&self) -> Result<(), Error> {
        for oid in &self.doomed {
            if let Some((index, reason)) =
                self.packs.retained.iter().find(|(index, _)| index.contains(*oid))
            {
                let pack = index.path.with_extension(PACK_EXTENSION);
                return Err(refused(format!(
                    "purged object {oid} is in {}, {reason}",
                    pack.display()
                )));
            }
            if let Some((directory, _)) = self
                .alternates
                .iter()
                .find(|(_, odb)| odb.exists_ext(*oid, OdbLookupFlags::NO_REFRESH))
            {
                return Err(refused(format!(
                    "purged object {oid} is in the alternate object store {}, which belongs to another repository; purge it there first",
                    directory.display()
                )));
            }
        }
        Ok(())
    }

    fn is_packed(&self, oid: Oid) -> bool {
        self.written
            .iter()
            .chain(self.packs.retained.iter().map(|(index, _)| index))
            .any(|index| index.contains(oid))
    }

    fn is_borrowed(&self, oid: Oid) -> bool {
        self.alternates.iter().any(|(_, odb)| odb.exists_ext(oid, OdbLookupFlags::NO_REFRESH))
    }

    pub(crate) fn write_pack(&mut self, progress: Progress<'_>) -> Result<(), Error> {
        let mut unpacked: Vec<Oid> = self
            .walker
            .reachable
            .iter()
            .copied()
            .filter(|oid| !self.is_packed(*oid) && !self.is_borrowed(*oid))
            .collect();
        if unpacked.is_empty() {
            return Ok(());
        }
        unpacked.sort_unstable();
        let directory = objects_directory(self.repo).join(PACK_DIR);
        fs::create_dir_all(&directory).map_err(|error| file_error(&directory, &error))?;
        let total = self.walked + unpacked.len();
        let name = build_pack(self.repo.commondir(), &directory, &unpacked, &|packed| {
            progress(self.walked + packed.min(unpacked.len()), total)
        })?;
        let path = directory.join(format!("pack-{name}"));
        settle_pack(self.repo, &path)?;
        sync_path(&directory)?;
        let index =
            PackIndex::read(path.with_extension(INDEX_EXTENSION), oid_byte_len(self.repo)?)?;
        if let Some(lost) = unpacked.iter().find(|oid| !index.contains(**oid)) {
            return Err(refused(format!("object {lost} is missing from the new pack")));
        }
        self.written.push(index);
        progress(total, total)
    }

    pub(crate) fn execute(mut self) -> Result<(), Error> {
        let unattended = || Ok(());
        let roots = Roots::collect(self.repo, &Dropped::default())?;
        for oid in roots.protected.iter().flat_map(|(_, oids)| oids) {
            self.walker.enqueue(*oid)?;
        }
        self.walker.drain(&unattended)?;
        if self.doomed.iter().any(|oid| self.walker.reachable.contains(oid)) {
            return Err(refused(CHANGED));
        }
        for oid in &roots.unprotected {
            self.walker.adopt(*oid, &self.doomed, &unattended)?;
        }
        self.write_pack(&|_, _| Ok(()))?;
        remove_stale_derived_indexes(self.repo)?;
        self.delete_replaced_packs()?;
        self.delete_loose()?;
        self.require_purged_objects_gone()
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
            let is_needed = self.walker.reachable.contains(oid) && !self.is_packed(*oid);
            if !is_needed && file.is_unchanged()? {
                remove_file_if_present(&file.path)?;
            }
        }
        Ok(())
    }

    fn require_purged_objects_gone(&self) -> Result<(), Error> {
        let odb = Odb::open_ext(&objects_directory(self.repo), self.repo.object_format())
            .map_err(|error| git_err(OPERATION, error))?;
        let remaining: Vec<&Oid> = self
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
