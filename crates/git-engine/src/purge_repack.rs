use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use git2::{ObjectType, Odb, Oid, Repository};
use regex::bytes::Regex;
use shared_errors::Error;

use crate::repository::{git_err, open_repository_directory, open_repository_from_worktree};
use crate::validation::parse_repository_oid;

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
const GC_LOCK_FILE: &str = "gc.pid";
const GC_LOCK_FILE_LOCK: &str = "gc.pid.lock";
const GC_LOCK_STALE_AFTER: Duration = Duration::from_secs(12 * 60 * 60);
const GC_LOCK_MAX_ATTEMPTS: usize = 8;
const GC_LOCK_FIELD_SEPARATOR: char = ' ';
const PACK_EXTENSION: &str = "pack";
const KEEP_EXTENSION: &str = "keep";
const PROMISOR_EXTENSION: &str = "promisor";
const PACK_SIBLING_EXTENSIONS: [&str; 5] = ["pack", "idx", "bitmap", "rev", "mtimes"];
const MERGE_HEAD_FILE: &str = "MERGE_HEAD";
const ORIG_HEAD_FILE: &str = "ORIG_HEAD";
const CHERRY_PICK_HEAD_FILE: &str = "CHERRY_PICK_HEAD";
const REVERT_HEAD_FILE: &str = "REVERT_HEAD";
const REBASE_HEAD_FILE: &str = "REBASE_HEAD";
const AUTO_MERGE_FILE: &str = "AUTO_MERGE";
const MERGE_AUTOSTASH_FILE: &str = "MERGE_AUTOSTASH";
const FETCH_HEAD_FILE: &str = "FETCH_HEAD";
const SINGLE_OID_STATE_FILES: [&str; 6] = [
    ORIG_HEAD_FILE,
    CHERRY_PICK_HEAD_FILE,
    REVERT_HEAD_FILE,
    REBASE_HEAD_FILE,
    AUTO_MERGE_FILE,
    MERGE_AUTOSTASH_FILE,
];
const MULTI_OID_STATE_FILES: [&str; 2] = [MERGE_HEAD_FILE, FETCH_HEAD_FILE];
const STATE_DIRECTORIES: [&str; 3] = ["rebase-merge", "rebase-apply", "sequencer"];
const MAX_STATE_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_STATE_FILES_SCANNED: usize = 4_096;
const KNOWN_SAFE_EXTENSIONS: [&str; 6] = [
    "extensions.noop",
    "extensions.partialclone",
    "extensions.worktreeconfig",
    "extensions.objectformat",
    "extensions.relativeworktrees",
    "extensions.refstorage",
];
const PRECIOUS_OBJECTS_EXTENSION: &str = "extensions.preciousobjects";
const PARTIAL_CLONE_EXTENSION: &str = "extensions.partialclone";
const REFSTORAGE_EXTENSION: &str = "extensions.refstorage";
const REFTABLE_VALUE: &str = "reftable";
const EXTENSIONS_GLOB: &str = "extensions.*";
const CHECKPOINT_STRIDE: usize = 512;
const PACKBUILDER_AUTO_THREADS: u32 = 0;
const REFLOGS_DIR: &str = "logs";
const MAX_REFLOG_FILES_SCANNED: usize = 65_536;
const MAX_REFLOG_FILE_BYTES: u64 = 64 * 1024 * 1024;
const REPLACE_REF_PREFIX: &[u8] = b"refs/replace/";
const GRAFTS_LINE_SEPARATOR: char = ' ';
const ALTERNATES_FILE: &str = "info/alternates";
const SPLIT_INDEX_EXTENSION_SIGNATURE: &[u8; 4] = b"link";
const SPARSE_INDEX_CONFIG: &str = "core.sparseindex";
const REUC_SIGNATURE: &[u8; 4] = b"REUC";
const CACHE_TREE_SIGNATURE: &[u8; 4] = b"TREE";
const CACHE_TREE_INVALID_COUNT: &str = "-1";
const INDEX_SIGNATURE: &[u8; 4] = b"DIRC";
const INDEX_HEADER_BYTES: usize = 12;
const INDEX_FIXED_STAT_BYTES: usize = 40;
const INDEX_FLAGS_BYTES: usize = 2;
const INDEX_EXTENDED_FLAG: u16 = 0x4000;
const INDEX_EXTENDED_EXTRA_BYTES: usize = 2;
const INDEX_PAD_ALIGN: usize = 8;
const INDEX_CHECKSUM_BYTES_SHA1: usize = 20;
const INDEX_CHECKSUM_BYTES_SHA256: usize = 32;
const EXTENSION_HEADER_BYTES: usize = 8;
const MAX_INDEX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const OID_BYTES_SHA1: usize = 20;
const OID_BYTES_SHA256: usize = 32;

type PackSnapshot = (PathBuf, SystemTime, u64);

pub(crate) struct RepackPlan {
    pub reachable: Vec<Oid>,
    pub old_packs: Vec<PathBuf>,
    pub loose: Vec<Oid>,
    pack_snapshots: Vec<PackSnapshot>,
    loose_snapshots: HashMap<Oid, (SystemTime, u64)>,
    _lock: GcLock,
}

fn loose_object_path(repo: &Repository, oid: Oid) -> PathBuf {
    let hex = oid.to_string();
    let (shard, rest) = hex.split_at(2);
    loose_directory(repo).join(shard).join(rest)
}

fn refused(reason: impl Into<String>) -> Error {
    Error::HistoryPurgeRefused { reason: reason.into() }
}

fn local_hostname() -> Result<String, Error> {
    let mut buffer = vec![0_u8; 256];
    let result =
        unsafe { libc::gethostname(buffer.as_mut_ptr().cast::<libc::c_char>(), buffer.len()) };
    if result != 0 {
        return Err(refused(std::io::Error::last_os_error().to_string()));
    }
    let nul = buffer.iter().position(|&byte| byte == 0).unwrap_or(buffer.len());
    Ok(String::from_utf8_lossy(&buffer[..nul]).into_owned())
}

struct GcLock {
    path: PathBuf,
    held: bool,
}

impl GcLock {
    fn acquire(commondir: &Path) -> Result<Self, Error> {
        let path = commondir.join(GC_LOCK_FILE);
        let lock_path = commondir.join(GC_LOCK_FILE_LOCK);
        for _ in 0..GC_LOCK_MAX_ATTEMPTS {
            if Self::try_claim(&path, &lock_path)? {
                return Ok(Self { path, held: true });
            }
            if !Self::stale(&path)? {
                return Err(refused(format!(
                    "another repack or gc already holds {}",
                    path.display()
                )));
            }
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(refused(error.to_string())),
            }
        }
        Err(refused(format!("could not claim {} after repeated contention", path.display())))
    }

    fn try_claim(path: &Path, lock_path: &Path) -> Result<bool, Error> {
        let mut file = match fs::OpenOptions::new().write(true).create_new(true).open(lock_path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
            Err(error) => return Err(refused(error.to_string())),
        };
        let hostname = local_hostname()?;
        write!(file, "{}{GC_LOCK_FIELD_SEPARATOR}{hostname}", std::process::id())
            .map_err(|error| refused(error.to_string()))?;
        file.sync_all().map_err(|error| refused(error.to_string()))?;
        drop(file);
        match fs::hard_link(lock_path, path) {
            Ok(()) => {
                fs::remove_file(lock_path).map_err(|error| refused(error.to_string()))?;
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                fs::remove_file(lock_path).map_err(|error| refused(error.to_string()))?;
                Ok(false)
            }
            Err(error) => {
                let _ = fs::remove_file(lock_path);
                Err(refused(error.to_string()))
            }
        }
    }

    #[cfg(unix)]
    fn stale(path: &Path) -> Result<bool, Error> {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(refused(error.to_string())),
        };
        let age_exceeded = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|elapsed| elapsed >= GC_LOCK_STALE_AFTER);
        if age_exceeded {
            return Ok(true);
        }
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(refused(error.to_string())),
        };
        let Some((pid_text, host_text)) = text.split_once(GC_LOCK_FIELD_SEPARATOR) else {
            return Ok(false);
        };
        let Ok(pid) = pid_text.trim().parse::<i32>() else {
            return Ok(false);
        };
        if host_text.trim() != local_hostname()? {
            return Ok(false);
        }
        let signalled = unsafe { libc::kill(pid, 0) };
        let no_such_process =
            signalled != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        Ok(no_such_process)
    }

    #[cfg(not(unix))]
    fn stale(_path: &Path) -> Result<bool, Error> {
        Ok(false)
    }
}

impl Drop for GcLock {
    fn drop(&mut self) {
        if self.held {
            let _ = fs::remove_file(&self.path);
        }
    }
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

fn collect_graft_roots(walker: &mut Walker<'_>, repo: &Repository) -> Result<(), Error> {
    let path = repo.commondir().join(GRAFTS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(refused(error.to_string())),
    };
    for line in text.lines().filter(|line| !line.is_empty()) {
        for field in line.split(GRAFTS_LINE_SEPARATOR).filter(|field| !field.is_empty()) {
            let oid = parse_repository_oid(repo, field)
                .map_err(|_| refused(format!("unreadable grafts entry {field}")))?;
            walker.enqueue(oid)?;
        }
    }
    Ok(())
}

struct RepositoryMode {
    partial_clone: bool,
    reftable: bool,
}

pub(crate) fn is_partial_clone(repo: &Repository) -> Result<bool, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let mut entries =
        config.entries(Some(EXTENSIONS_GLOB)).map_err(|error| git_err(OPERATION, error))?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(OPERATION, error))?;
        let name = entry.name().map_err(|error| git_err(OPERATION, error))?;
        if name.eq_ignore_ascii_case(PARTIAL_CLONE_EXTENSION) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn detect_repository_mode(repo: &Repository) -> Result<RepositoryMode, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let mut entries =
        config.entries(Some(EXTENSIONS_GLOB)).map_err(|error| git_err(OPERATION, error))?;
    let mut partial_clone = false;
    let mut reftable = false;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(OPERATION, error))?;
        let name = entry.name().map_err(|error| git_err(OPERATION, error))?;
        if name.eq_ignore_ascii_case(PRECIOUS_OBJECTS_EXTENSION) {
            return Err(refused(
                "extensions.preciousObjects is set; purge refuses destructive gc on preciousObjects repositories",
            ));
        }
        if !KNOWN_SAFE_EXTENSIONS.iter().any(|allowed| allowed.eq_ignore_ascii_case(name)) {
            return Err(refused(format!("unsupported repository extension {name}")));
        }
        if name.eq_ignore_ascii_case(PARTIAL_CLONE_EXTENSION) {
            partial_clone = true;
        }
        if name.eq_ignore_ascii_case(REFSTORAGE_EXTENSION) {
            reftable =
                entry.value().is_some_and(|value| value.eq_ignore_ascii_case(REFTABLE_VALUE));
        }
    }
    let sparse_index = match config.get_bool(SPARSE_INDEX_CONFIG) {
        Ok(value) => value,
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    if sparse_index {
        return Err(refused("core.sparseIndex is set; purge does not support sparse indexes yet"));
    }
    Ok(RepositoryMode { partial_clone, reftable })
}

fn pack_directory(repo: &Repository) -> PathBuf {
    repo.commondir().join(OBJECTS_DIR).join(PACK_DIR)
}

fn snapshot_packs(repo: &Repository) -> Result<(Vec<PathBuf>, Vec<PackSnapshot>), Error> {
    let directory = pack_directory(repo);
    let mut candidates = Vec::new();
    let mut snapshots = Vec::new();
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((candidates, snapshots));
        }
        Err(error) => return Err(refused(error.to_string())),
    };
    for entry in entries {
        let entry = entry.map_err(|error| refused(error.to_string()))?;
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some(PACK_EXTENSION) {
            continue;
        }
        let stem = path.with_extension("");
        let keep = stem.with_extension(KEEP_EXTENSION);
        let promisor = stem.with_extension(PROMISOR_EXTENSION);
        if keep.exists() || promisor.exists() {
            continue;
        }
        let metadata = entry.metadata().map_err(|error| refused(error.to_string()))?;
        let modified = metadata.modified().map_err(|error| refused(error.to_string()))?;
        snapshots.push((path.clone(), modified, metadata.len()));
        candidates.push(path);
    }
    Ok((candidates, snapshots))
}

fn loose_directory(repo: &Repository) -> PathBuf {
    repo.commondir().join(OBJECTS_DIR)
}

fn snapshot_loose(repo: &Repository) -> Result<Vec<(Oid, PathBuf, SystemTime, u64)>, Error> {
    let root = loose_directory(repo);
    let mut found = Vec::new();
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(error) => return Err(refused(error.to_string())),
    };
    for shard in entries {
        let shard = shard.map_err(|error| refused(error.to_string()))?;
        let shard_name = shard.file_name();
        let Some(shard_text) = shard_name.to_str() else { continue };
        if shard_text.len() != 2 || !shard_text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let shard_path = shard.path();
        if !shard_path.is_dir() {
            continue;
        }
        for file in fs::read_dir(&shard_path).map_err(|error| refused(error.to_string()))? {
            let file = file.map_err(|error| refused(error.to_string()))?;
            let name = file.file_name();
            let Some(name_text) = name.to_str() else { continue };
            let hex = format!("{shard_text}{name_text}");
            let Ok(oid) = Oid::from_str(&hex) else { continue };
            let metadata = file.metadata().map_err(|error| refused(error.to_string()))?;
            let modified = metadata.modified().map_err(|error| refused(error.to_string()))?;
            found.push((oid, file.path(), modified, metadata.len()));
        }
    }
    Ok(found)
}

pub(crate) struct Walker<'repo> {
    repo: &'repo Repository,
    shallow: HashSet<Oid>,
    partial_clone: bool,
    reachable: HashSet<Oid>,
    commits: HashSet<Oid>,
    commit_queue: VecDeque<Oid>,
    tree_queue: VecDeque<Oid>,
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
            partial_clone,
            reachable: HashSet::new(),
            commits: HashSet::new(),
            commit_queue: VecDeque::new(),
            tree_queue: VecDeque::new(),
            processed: 0,
        }
    }

    pub(crate) fn into_reachable_commits(self) -> (HashSet<Oid>, HashSet<Oid>) {
        (self.reachable, self.commits)
    }

    pub(crate) fn enqueue_best_effort(&mut self, oid: Oid) -> Result<(), Error> {
        if self.reachable.contains(&oid) {
            return Ok(());
        }
        let exists = self.repo.odb().map_err(|error| git_err(OPERATION, error))?.exists(oid);
        if !exists {
            return Ok(());
        }
        self.enqueue(oid)
    }

    pub(crate) fn enqueue(&mut self, oid: Oid) -> Result<(), Error> {
        if self.reachable.contains(&oid) {
            return Ok(());
        }
        let header = self.repo.odb().and_then(|odb| odb.read_header(oid));
        let (_, kind) = match header {
            Ok(header) => header,
            Err(error) if self.partial_clone && error.code() == git2::ErrorCode::NotFound => {
                return Ok(());
            }
            Err(error) => return Err(missing_object(oid, error)),
        };
        self.reachable.insert(oid);
        match kind {
            ObjectType::Blob => {}
            ObjectType::Tree => self.tree_queue.push_back(oid),
            ObjectType::Commit => {
                self.commits.insert(oid);
                self.commit_queue.push_back(oid);
            }
            ObjectType::Tag => {
                let tag = self.repo.find_tag(oid).map_err(|error| git_err(OPERATION, error))?;
                self.enqueue(tag.target_id())?;
            }
            other => return Err(refused(format!("object {oid} has unexpected kind {other:?}"))),
        }
        Ok(())
    }

    pub(crate) fn drain(
        &mut self,
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        loop {
            if let Some(oid) = self.commit_queue.pop_front() {
                self.commit(oid)?;
                self.tick(checkpoint)?;
                continue;
            }
            if let Some(oid) = self.tree_queue.pop_front() {
                self.tree(oid)?;
                self.tick(checkpoint)?;
                continue;
            }
            break;
        }
        Ok(())
    }

    fn tick(&mut self, checkpoint: &dyn Fn() -> Result<(), Error>) -> Result<(), Error> {
        self.processed += 1;
        if self.processed.is_multiple_of(CHECKPOINT_STRIDE) {
            checkpoint()?;
        }
        Ok(())
    }

    fn commit(&mut self, oid: Oid) -> Result<(), Error> {
        let commit = self.repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        self.enqueue(commit.tree_id())?;
        if self.shallow.contains(&oid) {
            return Ok(());
        }
        let parents: Vec<Oid> = commit.parent_ids().collect();
        for parent in parents {
            self.enqueue(parent)?;
        }
        Ok(())
    }

    fn tree(&mut self, oid: Oid) -> Result<(), Error> {
        let tree = self.repo.find_tree(oid).map_err(|error| git_err(OPERATION, error))?;
        for entry in tree.iter() {
            match entry.kind() {
                Some(ObjectType::Commit) => {}
                Some(ObjectType::Tree | ObjectType::Blob) => self.enqueue(entry.id())?,
                other => {
                    return Err(refused(format!(
                        "tree {oid} entry {} has unsupported kind {other:?}",
                        String::from_utf8_lossy(entry.name_bytes())
                    )));
                }
            }
        }
        Ok(())
    }
}

fn missing_object(oid: Oid, error: git2::Error) -> Error {
    if error.code() == git2::ErrorCode::NotFound {
        refused(format!("missing object {oid}, required to be reachable"))
    } else {
        git_err(OPERATION, error)
    }
}

fn read_single_oid_file(
    repo: &Repository,
    gitdir: &Path,
    name: &str,
) -> Result<Option<Oid>, Error> {
    let path = gitdir.join(name);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(refused(error.to_string())),
    };
    let text =
        std::str::from_utf8(&bytes).map_err(|_| refused(format!("{name} is not valid UTF-8")))?;
    let value = text.trim_end_matches('\n');
    if value.is_empty() {
        return Ok(None);
    }
    parse_repository_oid(repo, value).map(Some).map_err(|_| refused(format!("unreadable {name}")))
}

fn read_multi_oid_file(
    repo: &Repository,
    gitdir: &Path,
    name: &str,
    first_field_only: bool,
) -> Result<Vec<Oid>, Error> {
    let path = gitdir.join(name);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(refused(error.to_string())),
    };
    let text =
        std::str::from_utf8(&bytes).map_err(|_| refused(format!("{name} is not valid UTF-8")))?;
    let mut oids = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let field = if first_field_only {
            let mut parts = line.splitn(2, ['\t', ' ']);
            parts.next().ok_or_else(|| refused(format!("unreadable {name} entry")))?
        } else {
            line
        };
        oids.push(
            parse_repository_oid(repo, field)
                .map_err(|_| refused(format!("unreadable {name} entry")))?,
        );
    }
    Ok(oids)
}

fn hex_oid_tokens() -> Result<Regex, Error> {
    Regex::new(r"(?-u)\b[0-9a-fA-F]{64}\b|\b[0-9a-fA-F]{40}\b")
        .map_err(|error| refused(error.to_string()))
}

fn scan_state_directory(repo: &Repository, gitdir: &Path, name: &str) -> Result<Vec<Oid>, Error> {
    let root = gitdir.join(name);
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let pattern = hex_oid_tokens()?;
    let mut found = Vec::new();
    let mut pending = vec![root];
    let mut scanned = 0usize;
    while let Some(directory) = pending.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(refused(error.to_string())),
        };
        for entry in entries {
            let entry = entry.map_err(|error| refused(error.to_string()))?;
            let path = entry.path();
            let file_type = entry.file_type().map_err(|error| refused(error.to_string()))?;
            if file_type.is_dir() {
                pending.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            scanned += 1;
            if scanned > MAX_STATE_FILES_SCANNED {
                return Err(refused(format!("{} has too many state files to scan safely", name)));
            }
            let metadata = entry.metadata().map_err(|error| refused(error.to_string()))?;
            if metadata.len() > MAX_STATE_FILE_BYTES {
                return Err(refused(format!(
                    "state file {} exceeds the scan size bound",
                    path.display()
                )));
            }
            let mut file = fs::File::open(&path).map_err(|error| refused(error.to_string()))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(|error| refused(error.to_string()))?;
            for candidate in pattern.find_iter(&bytes) {
                let Ok(text) = std::str::from_utf8(candidate.as_bytes()) else { continue };
                if let Ok(oid) = parse_repository_oid(repo, text) {
                    found.push(oid);
                }
            }
        }
    }
    Ok(found)
}

fn each_worktree_gitdir(repo: &Repository) -> Result<Vec<(Repository, PathBuf)>, Error> {
    let main = open_repository_directory(repo.commondir(), OPERATION)?;
    let main_gitdir = main.path().to_path_buf();
    let mut repositories = vec![(main, main_gitdir)];
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        let linked = open_repository_from_worktree(&worktree, OPERATION)?;
        let gitdir = linked.path().to_path_buf();
        repositories.push((linked, gitdir));
    }
    Ok(repositories)
}

fn oid_byte_len(repo: &Repository) -> usize {
    match repo.object_format() {
        git2::ObjectFormat::Sha256 => OID_BYTES_SHA256,
        _ => OID_BYTES_SHA1,
    }
}

fn index_checksum_len(oid_len: usize) -> usize {
    if oid_len == OID_BYTES_SHA256 {
        INDEX_CHECKSUM_BYTES_SHA256
    } else {
        INDEX_CHECKSUM_BYTES_SHA1
    }
}

fn read_u16_be(bytes: &[u8], offset: usize) -> Result<u16, Error> {
    let slice = bytes.get(offset..offset + 2).ok_or_else(|| refused("index file truncated"))?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Result<u32, Error> {
    let slice = bytes.get(offset..offset + 4).ok_or_else(|| refused("index file truncated"))?;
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
            let byte = *bytes.get(offset).ok_or_else(|| refused("index file truncated"))?;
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
        let Some((count_text, subtree_text)) = line.split_once(GRAFTS_LINE_SEPARATOR) else {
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

struct IndexRoots {
    reuc: Vec<Oid>,
    cache_tree: Vec<Oid>,
}

fn index_extension_roots(repo: &Repository, index_path: &Path) -> Result<IndexRoots, Error> {
    let metadata = match fs::metadata(index_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(IndexRoots { reuc: Vec::new(), cache_tree: Vec::new() });
        }
        Err(error) => return Err(refused(error.to_string())),
    };
    if metadata.len() > MAX_INDEX_FILE_BYTES {
        return Err(refused("index file exceeds the scan size bound"));
    }
    let bytes = fs::read(index_path).map_err(|error| refused(error.to_string()))?;
    if bytes.len() < INDEX_HEADER_BYTES || &bytes[0..4] != INDEX_SIGNATURE {
        return Err(refused("index file has no DIRC signature"));
    }
    let version = read_u32_be(&bytes, 4)?;
    let entry_count = read_u32_be(&bytes, 8)?;
    let oid_len = oid_byte_len(repo);
    let mut cursor = INDEX_HEADER_BYTES;
    for _ in 0..entry_count {
        cursor = skip_index_entry(&bytes, cursor, version, oid_len)?;
    }
    let checksum_len = index_checksum_len(oid_len);
    let mut reuc = Vec::new();
    let mut cache_tree = Vec::new();
    while cursor + EXTENSION_HEADER_BYTES + checksum_len <= bytes.len() {
        let signature =
            bytes.get(cursor..cursor + 4).ok_or_else(|| refused("index file truncated"))?;
        let size = read_u32_be(&bytes, cursor + 4)? as usize;
        let body_start = cursor + EXTENSION_HEADER_BYTES;
        let body_end =
            body_start.checked_add(size).ok_or_else(|| refused("index extension size overflow"))?;
        if body_end > bytes.len() {
            return Err(refused("index extension runs past end of file"));
        }
        if signature == SPLIT_INDEX_EXTENSION_SIGNATURE {
            return Err(refused("split index is not supported"));
        }
        if signature == REUC_SIGNATURE {
            collect_reuc_oids(&bytes[body_start..body_end], oid_len, &mut reuc)?;
        }
        if signature == CACHE_TREE_SIGNATURE {
            collect_cache_tree_oids(&bytes[body_start..body_end], oid_len, &mut cache_tree)?;
        }
        cursor = body_end;
    }
    Ok(IndexRoots { reuc, cache_tree })
}

fn collect_worktree_roots(walker: &mut Walker<'_>, repo: &Repository) -> Result<(), Error> {
    for (worktree_repo, gitdir) in each_worktree_gitdir(repo)? {
        if !worktree_repo.is_bare() {
            match worktree_repo.head() {
                Ok(head) if !head.is_branch() => {
                    if let Some(oid) = head.target() {
                        walker.enqueue(oid)?;
                    }
                }
                Ok(_) => {}
                Err(error)
                    if error.code() == git2::ErrorCode::UnbornBranch
                        || error.code() == git2::ErrorCode::NotFound => {}
                Err(error) => return Err(git_err(OPERATION, error)),
            }
        }
        for name in SINGLE_OID_STATE_FILES {
            if let Some(oid) = read_single_oid_file(&worktree_repo, &gitdir, name)? {
                walker.enqueue(oid)?;
            }
        }
        for name in MULTI_OID_STATE_FILES {
            for oid in read_multi_oid_file(&worktree_repo, &gitdir, name, name == FETCH_HEAD_FILE)?
            {
                walker.enqueue(oid)?;
            }
        }
        for name in STATE_DIRECTORIES {
            for oid in scan_state_directory(&worktree_repo, &gitdir, name)? {
                walker.enqueue(oid)?;
            }
        }
        let mut index = worktree_repo.index().map_err(|error| git_err(OPERATION, error))?;
        index.read(true).map_err(|error| git_err(OPERATION, error))?;
        let gitlink_mode = u32::from(git2::FileMode::Commit);
        for entry in index.iter() {
            if entry.mode == gitlink_mode {
                continue;
            }
            walker.enqueue(entry.id)?;
        }
        if let Some(index_path) = index.path().map(Path::to_path_buf) {
            let roots = index_extension_roots(&worktree_repo, &index_path)?;
            for oid in roots.reuc {
                walker.enqueue(oid)?;
            }
            for oid in roots.cache_tree {
                walker.enqueue_best_effort(oid)?;
            }
        }
    }
    Ok(())
}

fn enqueue_replace_target(
    walker: &mut Walker<'_>,
    repo: &Repository,
    name_bytes: &[u8],
) -> Result<(), Error> {
    let Some(suffix) = name_bytes.strip_prefix(REPLACE_REF_PREFIX) else { return Ok(()) };
    let hex = std::str::from_utf8(suffix)
        .map_err(|_| refused("refs/replace/* entry name is not valid hex"))?;
    let oid = parse_repository_oid(repo, hex)
        .map_err(|_| refused(format!("unreadable replaced object oid {hex}")))?;
    walker.enqueue(oid)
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

fn collect_ref_roots(walker: &mut Walker<'_>, repo: &Repository) -> Result<(), Error> {
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        if let Some(oid) = resolved_reference_target(&reference)? {
            walker.enqueue(oid)?;
        }
        let name_bytes = reference.name_bytes().to_vec();
        enqueue_replace_target(walker, repo, &name_bytes)?;
    }
    Ok(())
}

fn reflog_directory_files(root: &Path, scanned: &mut usize) -> Result<Vec<PathBuf>, Error> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(refused(error.to_string())),
        };
        for entry in entries {
            let entry = entry.map_err(|error| refused(error.to_string()))?;
            let file_type = entry.file_type().map_err(|error| refused(error.to_string()))?;
            let path = entry.path();
            if file_type.is_dir() {
                pending.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            *scanned += 1;
            if *scanned > MAX_REFLOG_FILES_SCANNED {
                return Err(refused("too many reflog files to scan safely"));
            }
            found.push(path);
        }
    }
    Ok(found)
}

fn parse_reflog_bytes(
    walker: &mut Walker<'_>,
    repo: &Repository,
    bytes: &[u8],
    source: &Path,
) -> Result<(), Error> {
    for line in bytes.split(|&byte| byte == b'\n') {
        if line.is_empty() {
            continue;
        }
        let mut fields = line.splitn(3, |&byte| byte == b' ');
        let old_hex = fields
            .next()
            .ok_or_else(|| refused(format!("unreadable reflog line in {}", source.display())))?;
        let new_hex = fields
            .next()
            .ok_or_else(|| refused(format!("unreadable reflog line in {}", source.display())))?;
        for hex in [old_hex, new_hex] {
            let text = std::str::from_utf8(hex).map_err(|_| {
                refused(format!("reflog entry in {} is not valid UTF-8", source.display()))
            })?;
            let oid = parse_repository_oid(repo, text)
                .map_err(|_| refused(format!("unreadable reflog oid in {}", source.display())))?;
            if !oid.is_zero() {
                walker.enqueue(oid)?;
            }
        }
    }
    Ok(())
}

fn collect_raw_reflogs(walker: &mut Walker<'_>, repo: &Repository) -> Result<(), Error> {
    let mut scanned = 0usize;
    for (worktree_repo, gitdir) in each_worktree_gitdir(repo)? {
        let logs_root = gitdir.join(REFLOGS_DIR);
        for path in reflog_directory_files(&logs_root, &mut scanned)? {
            let metadata = fs::metadata(&path).map_err(|error| refused(error.to_string()))?;
            if metadata.len() > MAX_REFLOG_FILE_BYTES {
                return Err(refused(format!(
                    "reflog {} exceeds the scan size bound",
                    path.display()
                )));
            }
            let bytes = fs::read(&path).map_err(|error| refused(error.to_string()))?;
            parse_reflog_bytes(walker, &worktree_repo, &bytes, &path)?;
        }
    }
    Ok(())
}

pub(crate) fn plan(
    repo: &Repository,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepackPlan, Error> {
    let lock = GcLock::acquire(repo.commondir())?;
    let mode = detect_repository_mode(repo)?;
    if mode.reftable {
        return Err(refused(
            "reftable repositories are not supported by purge: reflog-based roots cannot be read from the reftable log format",
        ));
    }
    let (pack_candidates, pack_snapshots) = snapshot_packs(repo)?;
    let loose_candidates = snapshot_loose(repo)?;
    let shallow = shallow_boundaries(repo)?;
    let mut walker = Walker::with_partial_clone(repo, shallow, mode.partial_clone);
    collect_ref_roots(&mut walker, repo)?;
    collect_raw_reflogs(&mut walker, repo)?;
    collect_worktree_roots(&mut walker, repo)?;
    collect_graft_roots(&mut walker, repo)?;
    walker.drain(checkpoint)?;
    let mut loose = Vec::new();
    let mut loose_snapshots = HashMap::new();
    for (oid, _path, modified, len) in loose_candidates {
        if walker.reachable.contains(&oid) {
            continue;
        }
        loose.push(oid);
        loose_snapshots.insert(oid, (modified, len));
    }
    let old_packs = pack_candidates;
    Ok(RepackPlan {
        reachable: walker.reachable.into_iter().collect(),
        old_packs,
        loose,
        pack_snapshots,
        loose_snapshots,
        _lock: lock,
    })
}

fn unchanged(path: &Path, expected_modified: SystemTime, expected_len: u64) -> Result<bool, Error> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(refused(error.to_string())),
    };
    let modified = metadata.modified().map_err(|error| refused(error.to_string()))?;
    Ok(modified == expected_modified && metadata.len() == expected_len)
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

fn open_alternate_odbs(repo: &Repository) -> Result<Vec<Odb<'static>>, Error> {
    let format = repo.object_format();
    alternate_object_directories(repo)?
        .into_iter()
        .map(|directory| {
            Odb::open_ext(&directory, format).map_err(|error| git_err(OPERATION, error))
        })
        .collect()
}

fn is_local_object(repo: &Repository, alternates: &[Odb<'static>], oid: Oid) -> bool {
    if fs::symlink_metadata(loose_object_path(repo, oid)).is_ok() {
        return true;
    }
    !alternates.iter().any(|odb| odb.exists(oid))
}

fn write_pack(repo: &Repository, reachable: &[Oid]) -> Result<(), Error> {
    let alternates = open_alternate_odbs(repo)?;
    let local: Vec<Oid> =
        reachable.iter().copied().filter(|oid| is_local_object(repo, &alternates, *oid)).collect();
    if !local.is_empty() {
        let mut builder = repo.packbuilder().map_err(|error| git_err(OPERATION, error))?;
        builder.set_threads(PACKBUILDER_AUTO_THREADS);
        for oid in &local {
            builder.insert_object(*oid, None).map_err(|error| missing_object(*oid, error))?;
        }
        if builder.object_count() != local.len() {
            return Err(refused(
                "packbuilder object count does not match the computed local reachable set",
            ));
        }
        let directory = pack_directory(repo);
        fs::create_dir_all(&directory).map_err(|error| refused(error.to_string()))?;
        builder.write(&directory, 0).map_err(|error| git_err(OPERATION, error))?;
        if builder.written() != builder.object_count() {
            return Err(refused("packbuilder wrote fewer objects than it staged"));
        }
        sync_new_pack(&directory, builder.name_bytes())?;
    }
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    odb.refresh().map_err(|error| git_err(OPERATION, error))?;
    for oid in reachable {
        if !odb.exists(*oid) {
            return Err(refused(format!(
                "object {oid} is not retrievable from the object database after the repack"
            )));
        }
    }
    Ok(())
}

fn sync_new_pack(directory: &Path, name: Option<&[u8]>) -> Result<(), Error> {
    let Some(name) = name else { return Ok(()) };
    let name = String::from_utf8_lossy(name);
    for extension in ["pack", "idx"] {
        let path = directory.join(format!("pack-{name}.{extension}"));
        let file = fs::File::open(&path).map_err(|error| refused(error.to_string()))?;
        file.sync_all().map_err(|error| refused(error.to_string()))?;
    }
    let directory_handle = fs::File::open(directory).map_err(|error| refused(error.to_string()))?;
    directory_handle.sync_all().map_err(|error| refused(error.to_string()))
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

fn delete_old_packs(old_packs: &[PathBuf], snapshots: &[PackSnapshot]) -> Result<(), Error> {
    for pack in old_packs {
        let Some((_, modified, len)) = snapshots.iter().find(|(path, _, _)| path == pack) else {
            continue;
        };
        if !unchanged(pack, *modified, *len)? {
            continue;
        }
        let stem = pack.with_extension("");
        for extension in PACK_SIBLING_EXTENSIONS {
            remove_file_if_present(&stem.with_extension(extension))?;
        }
    }
    Ok(())
}

fn delete_loose(
    repo: &Repository,
    loose: &[Oid],
    snapshots: &HashMap<Oid, (SystemTime, u64)>,
) -> Result<(), Error> {
    for oid in loose {
        let Some((modified, len)) = snapshots.get(oid) else { continue };
        let path = loose_object_path(repo, *oid);
        if !unchanged(&path, *modified, *len)? {
            continue;
        }
        remove_file_if_present(&path)?;
    }
    Ok(())
}

pub(crate) fn execute(repo: &Repository, plan: RepackPlan) -> Result<(), Error> {
    write_pack(repo, &plan.reachable)?;
    remove_stale_derived_indexes(repo)?;
    delete_old_packs(&plan.old_packs, &plan.pack_snapshots)?;
    delete_loose(repo, &plan.loose, &plan.loose_snapshots)?;
    Ok(())
}
