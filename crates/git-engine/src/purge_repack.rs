use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use git2::{ObjectType, Oid, Repository};
use regex::bytes::Regex;
use shared_errors::Error;

use crate::repository::{git_err, open_repository_directory, open_repository_from_worktree};
use crate::validation::parse_repository_oid;

const OPERATION: &str = "purge_repack";
const OBJECTS_DIR: &str = "objects";
const PACK_DIR: &str = "pack";
const MULTI_PACK_INDEX: &str = "pack/multi-pack-index";
const COMMIT_GRAPH: &str = "info/commit-graph";
const COMMIT_GRAPH_CHAIN_DIR: &str = "info/commit-graphs";
const SHALLOW_FILE: &str = "shallow";
const GRAFTS_FILE: &str = "info/grafts";
const GC_LOCK_FILE: &str = "gc.pid";
const PACK_EXTENSION: &str = "pack";
const KEEP_EXTENSION: &str = "keep";
const PROMISOR_EXTENSION: &str = "promisor";
const PACK_SIBLING_EXTENSIONS: [&str; 4] = ["pack", "idx", "bitmap", "rev"];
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
const ALLOWED_EXTENSIONS: [&str; 2] = ["extensions.worktreeconfig", "extensions.objectformat"];
const EXTENSIONS_GLOB: &str = "extensions.*";
const CHECKPOINT_STRIDE: usize = 512;

pub(crate) struct RepackPlan {
    pub reachable: Vec<Oid>,
    pub old_packs: Vec<PathBuf>,
    pub loose: Vec<Oid>,
    pack_snapshots: Vec<(PathBuf, SystemTime, u64)>,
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

struct GcLock {
    path: PathBuf,
    held: bool,
}

impl GcLock {
    fn acquire(commondir: &Path) -> Result<Self, Error> {
        let path = commondir.join(GC_LOCK_FILE);
        if Self::try_create(&path)? {
            return Ok(Self { path, held: true });
        }
        if Self::stale(&path)? {
            fs::remove_file(&path).map_err(|error| refused(error.to_string()))?;
            if Self::try_create(&path)? {
                return Ok(Self { path, held: true });
            }
        }
        Err(refused(format!("another repack or gc already holds {}", path.display())))
    }

    fn try_create(path: &Path) -> Result<bool, Error> {
        match fs::OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(mut file) => {
                use std::io::Write;
                write!(file, "{}", std::process::id())
                    .map_err(|error| refused(error.to_string()))?;
                file.sync_all().map_err(|error| refused(error.to_string()))?;
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(refused(error.to_string())),
        }
    }

    #[cfg(unix)]
    fn stale(path: &Path) -> Result<bool, Error> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(refused(error.to_string())),
        };
        let Ok(pid) = text.trim().parse::<i32>() else {
            return Ok(false);
        };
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

fn refuse_unsupported_state(repo: &Repository) -> Result<(), Error> {
    let commondir = repo.commondir();
    let grafts = commondir.join(GRAFTS_FILE);
    match fs::metadata(&grafts) {
        Ok(metadata) if metadata.len() > 0 => {
            return Err(refused("info/grafts is present; purge refuses to run with legacy grafts"));
        }
        Ok(_) | Err(_) => {}
    }
    let mut replace_refs =
        repo.references_glob("refs/replace/*").map_err(|error| git_err(OPERATION, error))?;
    if replace_refs.next().is_some() {
        return Err(refused(
            "refs/replace/* is present; purge refuses while replacement refs exist",
        ));
    }
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let mut entries =
        config.entries(Some(EXTENSIONS_GLOB)).map_err(|error| git_err(OPERATION, error))?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(OPERATION, error))?;
        let name = entry.name().map_err(|error| git_err(OPERATION, error))?;
        if !ALLOWED_EXTENSIONS.iter().any(|allowed| allowed.eq_ignore_ascii_case(name)) {
            return Err(refused(format!("unsupported repository extension {name}")));
        }
    }
    Ok(())
}

fn pack_directory(repo: &Repository) -> PathBuf {
    repo.commondir().join(OBJECTS_DIR).join(PACK_DIR)
}

fn snapshot_packs(
    repo: &Repository,
) -> Result<(Vec<PathBuf>, Vec<(PathBuf, SystemTime, u64)>), Error> {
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
    reachable: HashSet<Oid>,
    commits: HashSet<Oid>,
    commit_queue: VecDeque<Oid>,
    tree_queue: VecDeque<Oid>,
    processed: usize,
}

impl<'repo> Walker<'repo> {
    pub(crate) fn new(repo: &'repo Repository, shallow: HashSet<Oid>) -> Self {
        Self {
            repo,
            shallow,
            reachable: HashSet::new(),
            commits: HashSet::new(),
            commit_queue: VecDeque::new(),
            tree_queue: VecDeque::new(),
            processed: 0,
        }
    }

    pub(crate) fn into_reachable(self) -> HashSet<Oid> {
        self.reachable
    }

    pub(crate) fn into_reachable_commits(self) -> (HashSet<Oid>, HashSet<Oid>) {
        (self.reachable, self.commits)
    }

    pub(crate) fn enqueue(&mut self, oid: Oid) -> Result<(), Error> {
        if self.reachable.contains(&oid) {
            return Ok(());
        }
        let (_, kind) = self
            .repo
            .odb()
            .and_then(|odb| odb.read_header(oid))
            .map_err(|error| missing_object(oid, error))?;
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
        if self.processed % CHECKPOINT_STRIDE == 0 {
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
            let mut parts = line.splitn(2, |byte: char| byte == '\t' || byte == ' ');
            match parts.next() {
                Some(field) => field,
                None => line,
            }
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

fn collect_worktree_roots(walker: &mut Walker<'_>, repo: &Repository) -> Result<(), Error> {
    for (worktree_repo, gitdir) in each_worktree_gitdir(repo)? {
        if !worktree_repo.is_bare() {
            let head = worktree_repo.head();
            match head {
                Ok(head) if !head.is_branch() => {
                    if let Some(oid) = head.target() {
                        walker.enqueue(oid)?;
                    }
                }
                Ok(_) | Err(_) => {}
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
    }
    Ok(())
}

fn collect_ref_roots(walker: &mut Walker<'_>, repo: &Repository) -> Result<(), Error> {
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        if let Some(oid) = reference.target() {
            walker.enqueue(oid)?;
        }
        let name = reference
            .name()
            .map_err(|error| refused(format!("reference name is not valid UTF-8: {error}")))?
            .to_owned();
        let reflog = match repo.reflog(&name) {
            Ok(reflog) => Some(reflog),
            Err(error) if error.code() == git2::ErrorCode::NotFound => None,
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        if let Some(reflog) = reflog {
            for entry in reflog.iter() {
                for oid in [entry.id_old(), entry.id_new()] {
                    if !oid.is_zero() {
                        walker.enqueue(oid)?;
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn plan(
    repo: &Repository,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RepackPlan, Error> {
    let lock = GcLock::acquire(repo.commondir())?;
    refuse_unsupported_state(repo)?;
    let (pack_candidates, pack_snapshots) = snapshot_packs(repo)?;
    let loose_candidates = snapshot_loose(repo)?;
    let shallow = shallow_boundaries(repo)?;
    let mut walker = Walker::new(repo, shallow);
    collect_ref_roots(&mut walker, repo)?;
    collect_worktree_roots(&mut walker, repo)?;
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

fn unchanged(path: &Path, expected_modified: SystemTime, expected_len: u64) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else { return false };
    let Ok(modified) = metadata.modified() else { return false };
    modified == expected_modified && metadata.len() == expected_len
}

fn write_pack(repo: &Repository, reachable: &[Oid]) -> Result<(), Error> {
    let mut builder = repo.packbuilder().map_err(|error| git_err(OPERATION, error))?;
    for oid in reachable {
        builder.insert_object(*oid, None).map_err(|error| missing_object(*oid, error))?;
    }
    if builder.object_count() != reachable.len() {
        return Err(refused("packbuilder object count does not match the computed reachable set"));
    }
    let directory = pack_directory(repo);
    fs::create_dir_all(&directory).map_err(|error| refused(error.to_string()))?;
    builder.write(&directory, 0).map_err(|error| git_err(OPERATION, error))?;
    if builder.written() != builder.object_count() {
        return Err(refused("packbuilder wrote fewer objects than it staged"));
    }
    sync_new_pack(&directory, builder.name_bytes())?;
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
        let path = objects.join(relative);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(refused(error.to_string())),
        }
    }
    let chain_dir = objects.join(COMMIT_GRAPH_CHAIN_DIR);
    match fs::remove_dir_all(&chain_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(refused(error.to_string())),
    }
    Ok(())
}

fn delete_old_packs(
    old_packs: &[PathBuf],
    snapshots: &[(PathBuf, SystemTime, u64)],
) -> Result<(), Error> {
    for pack in old_packs {
        let Some((_, modified, len)) = snapshots.iter().find(|(path, _, _)| path == pack) else {
            continue;
        };
        if !unchanged(pack, *modified, *len) {
            continue;
        }
        let stem = pack.with_extension("");
        for extension in PACK_SIBLING_EXTENSIONS {
            let sibling = stem.with_extension(extension);
            match fs::remove_file(&sibling) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(refused(error.to_string())),
            }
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
        if !unchanged(&path, *modified, *len) {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(refused(error.to_string())),
        }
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
