use std::collections::BTreeMap;
use std::fs::Metadata;
use std::path::Path;
use std::time::Instant;

use git2::{Index, IndexEntry, ObjectType, Oid, Repository, Tree, TreeWalkMode, TreeWalkResult};
use shared_errors::Error;
use shared_types::{SubmoduleDirty, SubmoduleDirtyUnknown};

use crate::repository::git_err;
use crate::submodules::SUBMODULE_HEAD_TREE_OPERATION;
use crate::submodules::limits::{
    CANCEL_CHECK_INTERVAL, DIRTY_TIME_BUDGET, EXECUTABLE_FILE_MODE, GITLINK_MODE,
    MAX_CHILD_HEAD_TREE_ENTRIES, MAX_CHILD_INDEX_ENTRIES, MAX_CHILD_WALK_DEPTH,
    MAX_CHILD_WALK_ENTRIES, MAX_CONTENT_CHECK_FILES, MAX_CONTENT_FILE_BYTES,
    MAX_CONTENT_TOTAL_BYTES, MAX_DIRTY_FINDINGS, MAX_HEAD_TREE_DEPTH, MAX_IGNORE_QUERIES,
    MAX_LINK_TARGET_BYTES, OWNER_EXECUTE_BIT, REGULAR_FILE_MODE, SYMLINK_MODE,
};
use crate::submodules::metadata::{
    Head, IndexRead, MAX_TOTAL_TREE_BYTES, read_head, read_index, tree_size,
};
use crate::submodules::safe_read::{
    BoundedRead, Located, OpenMode, PATH_SEPARATOR, Resolver, read_bounded,
};

const GIT_DIRECTORY: &str = ".git";
const GITATTRIBUTES_FILE: &str = ".gitattributes";
const AUTOCRLF_KEY: &str = "core.autocrlf";
const EOL_KEY: &str = "core.eol";
const FILEMODE_KEY: &str = "core.filemode";
const AUTOCRLF_DISABLED: &str = "false";
const CONTENT_FILTER_CONFIG_OPERATION: &str = "submodule_content_filter_config";
const INDEX_STAGE_MASK: u16 = 0x3000;
const INDEX_STAGE_SHIFT: u16 = 12;

enum FilemodePolicy {
    Honored,
    Ignored,
    Unknown,
}

struct WorktreePolicy {
    index_seconds: Option<i64>,
    filtered: bool,
    filemode: FilemodePolicy,
}

struct Candidate {
    file: std::fs::File,
    oid: Oid,
    size: u64,
}

struct Scan {
    modified: u32,
    staged: u32,
    untracked: u32,
    truncated: bool,
    inconclusive: Option<SubmoduleDirtyUnknown>,
    deadline: Instant,
    visited: usize,
    ignore_queries: usize,
    content_budget: u64,
    ignore_budget: u64,
    ignore_base_ready: Option<bool>,
    ignore_inputs: BTreeMap<String, bool>,
}

impl Scan {
    fn new() -> Self {
        Self {
            modified: 0,
            staged: 0,
            untracked: 0,
            truncated: false,
            inconclusive: None,
            deadline: Instant::now() + DIRTY_TIME_BUDGET,
            visited: 0,
            ignore_queries: 0,
            content_budget: MAX_CONTENT_TOTAL_BYTES,
            ignore_budget: MAX_CONTENT_FILE_BYTES,
            ignore_base_ready: None,
            ignore_inputs: BTreeMap::new(),
        }
    }

    fn note(&mut self, reason: SubmoduleDirtyUnknown) {
        self.inconclusive.get_or_insert(reason);
    }

    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    fn exhausted(&self) -> bool {
        self.modified >= MAX_DIRTY_FINDINGS
            || self.staged >= MAX_DIRTY_FINDINGS
            || self.untracked >= MAX_DIRTY_FINDINGS
    }

    fn finish(self) -> SubmoduleDirty {
        if self.modified > 0 || self.staged > 0 || self.untracked > 0 {
            return SubmoduleDirty::Dirty {
                modified: self.modified,
                staged: self.staged,
                untracked: self.untracked,
                truncated: self.truncated || self.inconclusive.is_some(),
            };
        }
        match self.inconclusive {
            Some(reason) => SubmoduleDirty::Unknown { reason },
            None => SubmoduleDirty::Clean,
        }
    }
}

pub(super) fn scan_child_dirty(
    child: &Repository,
    workdir: &Path,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<SubmoduleDirty, Error> {
    let (index, modified_seconds) = match read_index(child, checkpoint)? {
        IndexRead::Available { index, modified_seconds } => (index, modified_seconds),
        IndexRead::TooLarge => {
            return Ok(SubmoduleDirty::Unknown { reason: SubmoduleDirtyUnknown::IndexTooLarge });
        }
        IndexRead::Unavailable => {
            return Ok(SubmoduleDirty::Unknown { reason: SubmoduleDirtyUnknown::ScanFailed });
        }
    };
    if index.len() > MAX_CHILD_INDEX_ENTRIES {
        return Ok(SubmoduleDirty::Unknown { reason: SubmoduleDirtyUnknown::IndexTooLarge });
    }

    let mut scan = Scan::new();
    let policy = WorktreePolicy {
        index_seconds: modified_seconds,
        filtered: content_filters_possible(child, &index)?,
        filemode: filemode_policy(child),
    };

    compare_staged(child, &index, &mut scan, checkpoint)?;

    let mut candidates = Vec::new();
    let mut resolver = Resolver::new(workdir);
    compare_worktree(&mut resolver, &index, &policy, &mut scan, &mut candidates, checkpoint)?;
    resolve_candidates(candidates, &mut scan, checkpoint)?;
    walk_untracked(child, workdir, &index, &mut scan, checkpoint)?;

    Ok(scan.finish())
}

fn compare_staged(
    child: &Repository,
    index: &Index,
    scan: &mut Scan,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let mut tracked = BTreeMap::new();
    match head_tree(child)? {
        HeadTree::Tree(tree) => {
            if !collect_tree(child, &tree, &mut tracked, checkpoint)? {
                scan.note(SubmoduleDirtyUnknown::HeadTreeBudgetExhausted);
                return Ok(());
            }
        }
        HeadTree::Unborn => {}
        HeadTree::Unreadable(reason) => {
            scan.note(reason);
            return Ok(());
        }
    }

    for position in 0..index.len() {
        if position % CANCEL_CHECK_INTERVAL == 0 {
            checkpoint()?;
            if scan.expired() {
                scan.truncated = true;
                scan.note(SubmoduleDirtyUnknown::TimeBudgetExhausted);
                return Ok(());
            }
        }
        if scan.staged >= MAX_DIRTY_FINDINGS {
            scan.truncated = true;
            return Ok(());
        }
        let Some(entry) = index.get(position) else {
            scan.note(SubmoduleDirtyUnknown::ScanFailed);
            return Ok(());
        };
        if entry_stage(&entry) != 0 {
            continue;
        }
        match tracked.remove(&entry.path) {
            Some((oid, mode)) if oid == entry.id && mode == entry.mode as i32 => {}
            Some(_) | None => scan.staged += 1,
        }
    }

    let deletions = tracked.len();
    let remaining = MAX_DIRTY_FINDINGS.saturating_sub(scan.staged);
    match u32::try_from(deletions) {
        Ok(count) if count <= remaining => scan.staged += count,
        Ok(_) | Err(_) => {
            scan.staged += remaining;
            scan.truncated = true;
        }
    }
    Ok(())
}

enum HeadTree<'repo> {
    Tree(Tree<'repo>),
    Unborn,
    Unreadable(SubmoduleDirtyUnknown),
}

fn head_tree(child: &Repository) -> Result<HeadTree<'_>, Error> {
    Ok(match read_head(child)? {
        Head::Tree(tree) => HeadTree::Tree(tree),
        Head::Unborn => HeadTree::Unborn,
        Head::Unavailable => HeadTree::Unreadable(SubmoduleDirtyUnknown::ScanFailed),
    })
}

fn collect_tree(
    repository: &Repository,
    tree: &Tree<'_>,
    tracked: &mut BTreeMap<Vec<u8>, (Oid, i32)>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    let mut overflowed = false;
    let mut visited = 0usize;
    let mut bytes = 0usize;
    let mut aborted_for_budget = false;
    let mut failure = None;
    let walked = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        visited += 1;
        if visited.is_multiple_of(CANCEL_CHECK_INTERVAL)
            && let Err(error) = checkpoint()
        {
            failure = Some(error);
            return TreeWalkResult::Abort;
        }
        if visited > MAX_CHILD_HEAD_TREE_ENTRIES
            || root.matches(PATH_SEPARATOR).count() >= MAX_HEAD_TREE_DEPTH
        {
            overflowed = true;
            aborted_for_budget = true;
            return TreeWalkResult::Abort;
        }
        if entry.kind() == Some(ObjectType::Tree) {
            match tree_size(repository, entry.id()) {
                Ok(Some(size)) if size <= MAX_TOTAL_TREE_BYTES.saturating_sub(bytes) => {
                    bytes += size;
                }
                Ok(Some(_)) | Ok(None) => {
                    overflowed = true;
                    return TreeWalkResult::Skip;
                }
                Err(error) => {
                    failure = Some(error);
                    return TreeWalkResult::Abort;
                }
            }
        }
        let filemode = entry.filemode();
        if filemode == GITLINK_MODE || entry.kind() == Some(ObjectType::Blob) {
            let mut path = root.as_bytes().to_vec();
            path.extend_from_slice(entry.name_bytes());
            tracked.insert(path, (entry.id(), filemode));
        }
        TreeWalkResult::Ok
    });
    if let Some(error) = failure {
        return Err(error);
    }
    if aborted_for_budget {
        return Ok(false);
    }
    walked.map_err(|error| git_err(SUBMODULE_HEAD_TREE_OPERATION, error))?;
    Ok(!overflowed)
}

fn compare_worktree(
    resolver: &mut Resolver,
    index: &Index,
    policy: &WorktreePolicy,
    scan: &mut Scan,
    candidates: &mut Vec<Candidate>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    for position in 0..index.len() {
        if position % CANCEL_CHECK_INTERVAL == 0 {
            checkpoint()?;
            if scan.expired() {
                scan.truncated = true;
                scan.note(SubmoduleDirtyUnknown::TimeBudgetExhausted);
                return Ok(());
            }
        }
        if scan.exhausted() {
            scan.truncated = true;
            return Ok(());
        }
        let Some(entry) = index.get(position) else {
            scan.note(SubmoduleDirtyUnknown::ScanFailed);
            return Ok(());
        };
        if entry_stage(&entry) != 0 {
            scan.modified += 1;
            continue;
        }
        if entry.mode as i32 == GITLINK_MODE {
            scan.note(SubmoduleDirtyUnknown::NestedChildOutOfScope);
            continue;
        }
        let Ok(relative) = std::str::from_utf8(&entry.path) else {
            scan.note(SubmoduleDirtyUnknown::PathNotUtf8);
            continue;
        };
        match resolver.locate(relative, OpenMode::Read) {
            Located::Absent => scan.modified += 1,
            Located::Refused => scan.note(SubmoduleDirtyUnknown::PathRefused),
            Located::Unreadable => scan.note(SubmoduleDirtyUnknown::ScanFailed),
            Located::Symlink => {
                compare_symlink(resolver.root(), relative, &entry, scan, checkpoint)?
            }
            Located::Opened(file) => compare_file(file, &entry, policy, scan, candidates),
        }
    }
    Ok(())
}

fn compare_symlink(
    root: &Path,
    relative: &str,
    entry: &IndexEntry,
    scan: &mut Scan,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    checkpoint()?;
    if entry.mode != SYMLINK_MODE {
        scan.modified += 1;
        return Ok(());
    }
    if scan.content_budget < MAX_LINK_TARGET_BYTES {
        scan.note(SubmoduleDirtyUnknown::ContentBudgetExhausted);
        return Ok(());
    }
    scan.content_budget -= MAX_LINK_TARGET_BYTES;
    let Ok(target) = std::fs::read_link(root.join(relative)) else {
        scan.note(SubmoduleDirtyUnknown::ScanFailed);
        return Ok(());
    };
    let Some(bytes) = link_target_bytes(&target) else {
        scan.note(SubmoduleDirtyUnknown::PathNotUtf8);
        return Ok(());
    };
    if bytes.len() as u64 > MAX_LINK_TARGET_BYTES {
        scan.note(SubmoduleDirtyUnknown::FileTooLarge);
        return Ok(());
    }
    match Oid::hash_object(ObjectType::Blob, bytes) {
        Ok(oid) if oid != entry.id => scan.modified += 1,
        Ok(_) => {}
        Err(_) => scan.note(SubmoduleDirtyUnknown::ScanFailed),
    }
    Ok(())
}

fn compare_file(
    file: std::fs::File,
    entry: &IndexEntry,
    policy: &WorktreePolicy,
    scan: &mut Scan,
    candidates: &mut Vec<Candidate>,
) {
    let Ok(metadata) = file.metadata() else {
        scan.note(SubmoduleDirtyUnknown::ScanFailed);
        return;
    };
    if !metadata.file_type().is_file() {
        scan.modified += 1;
        return;
    }
    if entry.mode == SYMLINK_MODE {
        scan.modified += 1;
        return;
    }
    let mode = worktree_mode(&metadata);
    if mode != entry.mode {
        if !executable_bit_only(mode, entry.mode) {
            scan.modified += 1;
            return;
        }
        match policy.filemode {
            FilemodePolicy::Honored => {
                scan.modified += 1;
                return;
            }
            FilemodePolicy::Ignored => {}
            FilemodePolicy::Unknown => scan.note(SubmoduleDirtyUnknown::FilemodeUnsupported),
        }
    }
    if metadata.len() != u64::from(entry.file_size) {
        if policy.filtered {
            scan.note(SubmoduleDirtyUnknown::ContentFiltersUnsupported);
            return;
        }
        scan.modified += 1;
        return;
    }
    if !racy(entry, policy.index_seconds) && stat_cache_matches(entry, &metadata) {
        return;
    }
    if policy.filtered {
        scan.note(SubmoduleDirtyUnknown::ContentFiltersUnsupported);
        return;
    }
    if candidates.len() >= MAX_CONTENT_CHECK_FILES {
        scan.note(SubmoduleDirtyUnknown::ContentBudgetExhausted);
        return;
    }
    candidates.push(Candidate { file, oid: entry.id, size: metadata.len() });
}

fn resolve_candidates(
    candidates: Vec<Candidate>,
    scan: &mut Scan,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    for candidate in candidates {
        checkpoint()?;
        if scan.expired() {
            scan.truncated = true;
            scan.note(SubmoduleDirtyUnknown::TimeBudgetExhausted);
            return Ok(());
        }
        if candidate.size > MAX_CONTENT_FILE_BYTES {
            scan.note(SubmoduleDirtyUnknown::FileTooLarge);
            continue;
        }
        if scan.content_budget == 0 {
            scan.note(SubmoduleDirtyUnknown::ContentBudgetExhausted);
            return Ok(());
        }
        let read_limit = MAX_CONTENT_FILE_BYTES.min(scan.content_budget);
        match read_bounded(&candidate.file, read_limit, checkpoint)? {
            BoundedRead::Complete(bytes) => {
                scan.content_budget = scan.content_budget.saturating_sub(bytes.len() as u64);
                match Oid::hash_object(ObjectType::Blob, &bytes) {
                    Ok(oid) if oid != candidate.oid => scan.modified += 1,
                    Ok(_) => {}
                    Err(_) => scan.note(SubmoduleDirtyUnknown::ScanFailed),
                }
            }
            BoundedRead::TooLarge => {
                scan.content_budget = scan.content_budget.saturating_sub(read_limit);
                scan.note(if read_limit < MAX_CONTENT_FILE_BYTES {
                    SubmoduleDirtyUnknown::ContentBudgetExhausted
                } else {
                    SubmoduleDirtyUnknown::FileTooLarge
                });
            }
            BoundedRead::Unreadable => {
                scan.content_budget = scan.content_budget.saturating_sub(read_limit);
                scan.note(SubmoduleDirtyUnknown::ScanFailed);
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn walk_untracked(
    child: &Repository,
    workdir: &Path,
    index: &Index,
    scan: &mut Scan,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let mut resolver = Resolver::new(workdir);
    let mut stack = vec![(String::new(), 0usize)];
    while let Some((prefix, depth)) = stack.pop() {
        checkpoint()?;
        if scan.expired() {
            scan.truncated = true;
            scan.note(SubmoduleDirtyUnknown::TimeBudgetExhausted);
            return Ok(());
        }
        let Located::Opened(directory) = resolver.directory(&prefix) else {
            scan.note(SubmoduleDirtyUnknown::PathRefused);
            continue;
        };
        let Ok(mut listing) = rustix::fs::Dir::read_from(&directory) else {
            scan.note(SubmoduleDirtyUnknown::ScanFailed);
            continue;
        };
        while let Some(record) = listing.read() {
            scan.visited += 1;
            if scan.visited.is_multiple_of(CANCEL_CHECK_INTERVAL) {
                checkpoint()?;
                if scan.expired() {
                    scan.truncated = true;
                    scan.note(SubmoduleDirtyUnknown::TimeBudgetExhausted);
                    return Ok(());
                }
            }
            if scan.visited > MAX_CHILD_WALK_ENTRIES {
                scan.truncated = true;
                scan.note(SubmoduleDirtyUnknown::WorktreeBudgetExhausted);
                return Ok(());
            }
            if scan.exhausted() {
                scan.truncated = true;
                return Ok(());
            }
            let Ok(record) = record else {
                scan.note(SubmoduleDirtyUnknown::ScanFailed);
                continue;
            };
            let Ok(name) = record.file_name().to_str() else {
                scan.note(SubmoduleDirtyUnknown::PathNotUtf8);
                continue;
            };
            if name == GIT_DIRECTORY || name == "." || name == ".." {
                continue;
            }
            let relative = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}{PATH_SEPARATOR}{name}")
            };
            let file_type = record.file_type();
            if file_type == rustix::fs::FileType::Unknown {
                scan.note(SubmoduleDirtyUnknown::ScanFailed);
                continue;
            }
            if index.get_path(Path::new(&relative), 0).is_some() {
                continue;
            }
            if file_type == rustix::fs::FileType::Directory && index_has_prefix(index, &relative) {
                if depth + 1 >= MAX_CHILD_WALK_DEPTH {
                    scan.truncated = true;
                    scan.note(SubmoduleDirtyUnknown::WorktreeBudgetExhausted);
                    continue;
                }
                stack.push((relative, depth + 1));
                continue;
            }
            scan.ignore_queries += 1;
            if scan.ignore_queries > MAX_IGNORE_QUERIES {
                scan.truncated = true;
                scan.note(SubmoduleDirtyUnknown::IgnoreBudgetExhausted);
                return Ok(());
            }
            if empty_ignore_sources(child, &mut resolver, &relative, scan, checkpoint)? {
                scan.untracked += 1;
            } else {
                scan.note(SubmoduleDirtyUnknown::UnsupportedIgnoreRules);
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn walk_untracked(
    _child: &Repository,
    _workdir: &Path,
    _index: &Index,
    scan: &mut Scan,
    _checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    scan.note(SubmoduleDirtyUnknown::ScanFailed);
    Ok(())
}

fn empty_ignore_sources(
    child: &Repository,
    worktree: &mut Resolver,
    relative: &str,
    scan: &mut Scan,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    if scan.ignore_base_ready.is_none() {
        let mut common = Resolver::new(child.commondir());
        let ready = no_external_excludes(child)
            && empty_ignore_file(
                &mut common,
                "info/exclude",
                "git:info/exclude",
                scan,
                checkpoint,
            )?;
        scan.ignore_base_ready = Some(ready);
    }
    if scan.ignore_base_ready != Some(true) {
        return Ok(false);
    }
    let mut parent = String::new();
    let mut components = relative.split(PATH_SEPARATOR).peekable();
    loop {
        let path = if parent.is_empty() {
            ".gitignore".to_string()
        } else {
            format!("{parent}/.gitignore")
        };
        let key = format!("worktree:{path}");
        if !empty_ignore_file(worktree, &path, &key, scan, checkpoint)? {
            return Ok(false);
        }
        let Some(component) = components.next() else {
            break;
        };
        if components.peek().is_none() {
            break;
        }
        if !parent.is_empty() {
            parent.push(PATH_SEPARATOR);
        }
        parent.push_str(component);
    }
    Ok(true)
}

fn empty_ignore_file(
    resolver: &mut Resolver,
    path: &str,
    key: &str,
    scan: &mut Scan,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    if let Some(ready) = scan.ignore_inputs.get(key) {
        return Ok(*ready);
    }
    checkpoint()?;
    let ready = match resolver.locate(path, OpenMode::Read) {
        Located::Absent => true,
        Located::Opened(file) => {
            let limit = super::limits::MAX_GITMODULES_BYTES.min(scan.ignore_budget);
            if limit == 0 {
                scan.note(SubmoduleDirtyUnknown::IgnoreBudgetExhausted);
                false
            } else {
                match read_bounded(&file, limit, checkpoint)? {
                    BoundedRead::Complete(bytes) => {
                        scan.ignore_budget = scan.ignore_budget.saturating_sub(bytes.len() as u64);
                        match std::str::from_utf8(&bytes) {
                            Ok(text) => text
                                .lines()
                                .all(|line| line.starts_with('#') || line.trim_end().is_empty()),
                            Err(_) => false,
                        }
                    }
                    BoundedRead::TooLarge => {
                        scan.ignore_budget = scan.ignore_budget.saturating_sub(limit);
                        scan.note(SubmoduleDirtyUnknown::IgnoreBudgetExhausted);
                        false
                    }
                    BoundedRead::Unreadable => {
                        scan.ignore_budget = scan.ignore_budget.saturating_sub(limit);
                        false
                    }
                }
            }
        }
        Located::Symlink | Located::Refused | Located::Unreadable => false,
    };
    scan.ignore_inputs.insert(key.to_string(), ready);
    Ok(ready)
}

fn no_external_excludes(child: &Repository) -> bool {
    let Ok(config) = child.config() else {
        return false;
    };
    match config.get_string("core.excludesfile") {
        Err(error) if error.code() == git2::ErrorCode::NotFound => {}
        Ok(_) | Err(_) => return false,
    }
    let configured = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty());
    let directory = match configured {
        Some(directory) => Some(std::path::PathBuf::from(directory)),
        None => std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config")),
    };
    match directory {
        Some(directory) => match std::fs::symlink_metadata(directory.join("git/ignore")) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Ok(_) | Err(_) => false,
        },
        None => false,
    }
}

fn index_has_prefix(index: &Index, directory: &str) -> bool {
    let needle = format!("{directory}{PATH_SEPARATOR}");
    let bytes = needle.as_bytes();
    let mut low = 0usize;
    let mut high = index.len();
    while low < high {
        let middle = low + (high - low) / 2;
        let Some(entry) = index.get(middle) else {
            return false;
        };
        if entry.path.as_slice() < bytes {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    match index.get(low) {
        Some(entry) => entry.path.starts_with(bytes),
        None => false,
    }
}

fn content_filters_possible(child: &Repository, index: &Index) -> Result<bool, Error> {
    for position in 0..index.len() {
        let Some(entry) = index.get(position) else {
            return Ok(true);
        };
        if is_gitattributes(&entry.path) {
            return Ok(true);
        }
    }
    let config = child.config().map_err(|error| git_err(CONTENT_FILTER_CONFIG_OPERATION, error))?;
    let autocrlf = match config.get_string(AUTOCRLF_KEY) {
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        result => Some(result.map_err(|error| git_err(CONTENT_FILTER_CONFIG_OPERATION, error))?),
    };
    if autocrlf.is_some_and(|value| !value.eq_ignore_ascii_case(AUTOCRLF_DISABLED)) {
        return Ok(true);
    }
    let eol = match config.get_string(EOL_KEY) {
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        result => Some(result.map_err(|error| git_err(CONTENT_FILTER_CONFIG_OPERATION, error))?),
    };
    Ok(eol.is_some())
}

fn filemode_policy(child: &Repository) -> FilemodePolicy {
    let Ok(config) = child.config() else {
        return FilemodePolicy::Unknown;
    };
    match config.get_bool(FILEMODE_KEY) {
        Ok(true) => FilemodePolicy::Honored,
        Ok(false) => FilemodePolicy::Ignored,
        Err(error) if error.code() == git2::ErrorCode::NotFound => FilemodePolicy::Honored,
        Err(_) => FilemodePolicy::Unknown,
    }
}

fn is_gitattributes(path: &[u8]) -> bool {
    let name = GITATTRIBUTES_FILE.as_bytes();
    if path == name {
        return true;
    }
    let nested = format!("{PATH_SEPARATOR}{GITATTRIBUTES_FILE}");
    path.ends_with(nested.as_bytes())
}

fn entry_stage(entry: &IndexEntry) -> u16 {
    (entry.flags & INDEX_STAGE_MASK) >> INDEX_STAGE_SHIFT
}

fn executable_bit_only(left: u32, right: u32) -> bool {
    (left == REGULAR_FILE_MODE && right == EXECUTABLE_FILE_MODE)
        || (left == EXECUTABLE_FILE_MODE && right == REGULAR_FILE_MODE)
}

fn racy(entry: &IndexEntry, index_seconds: Option<i64>) -> bool {
    match index_seconds {
        Some(seconds) => i64::from(entry.mtime.seconds()) >= seconds,
        None => true,
    }
}

#[cfg(unix)]
fn link_target_bytes(target: &Path) -> Option<&[u8]> {
    use std::os::unix::ffi::OsStrExt;
    Some(target.as_os_str().as_bytes())
}

#[cfg(not(unix))]
fn link_target_bytes(target: &Path) -> Option<&[u8]> {
    target.to_str().map(str::as_bytes)
}

#[cfg(unix)]
fn worktree_mode(metadata: &Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & OWNER_EXECUTE_BIT == 0 {
        REGULAR_FILE_MODE
    } else {
        EXECUTABLE_FILE_MODE
    }
}

#[cfg(not(unix))]
fn worktree_mode(_metadata: &Metadata) -> u32 {
    REGULAR_FILE_MODE
}

#[cfg(unix)]
fn stat_cache_matches(entry: &IndexEntry, metadata: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let truncated_inode = (metadata.ino() & u64::from(u32::MAX)) as u32;
    let truncated_device = (metadata.rdev() & u64::from(u32::MAX)) as u32;
    entry.ino == truncated_inode
        && entry.dev == truncated_device
        && i64::from(entry.ctime.seconds()) == metadata.ctime()
        && i64::from(entry.ctime.nanoseconds()) == metadata.ctime_nsec()
        && i64::from(entry.mtime.seconds()) == metadata.mtime()
        && i64::from(entry.mtime.nanoseconds()) == metadata.mtime_nsec()
}

#[cfg(not(unix))]
fn stat_cache_matches(_entry: &IndexEntry, _metadata: &Metadata) -> bool {
    false
}

#[cfg(test)]
#[path = "../../tests/unit/submodule_dirty.rs"]
mod tests;
