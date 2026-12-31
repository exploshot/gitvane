use std::collections::BTreeSet;
use std::path::{Component, Path};

use git2::{ObjectType, Oid, Repository, Tree, TreeWalkMode, TreeWalkResult};
use sha2::{Digest, Sha256};
use shared_errors::Error;

use crate::diff::resolve_tree;
use crate::mode_evidence::is_blob_mode;
use crate::repository::{git_err, open_repository};
use crate::revision::reachable_from_head;

pub const MAX_BLOB_TEXT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_AGENT_SETUP_INPUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_AGENT_SETUP_SYMLINK_DEPTH: usize = 16;
pub const MAX_MANIFEST_BLOB_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_MANIFEST_TREE_ENTRIES_WALKED: usize = 50_000;
pub const MAX_MANIFEST_TREE_DEPTH: usize = 32;
pub const MAX_MANIFEST_MATCHES: usize = 64;
pub const VENDORED_TREE_DIRECTORY_NAMES: [&str; 3] = ["node_modules", "vendor", "target"];

const BLOB_TOO_LARGE: &str = "anchor source blob exceeds the reconciliation read budget";
const MANIFEST_BLOB_TOO_LARGE: &str = "manifest blob exceeds the read size cap";
const TREE_ENTRY_NOT_BLOB: &str = "anchor source tree entry is not a blob";
const PATH_NOT_REPOSITORY_RELATIVE: &str =
    "anchor source path is not a repository-relative path without traversal";
const MANIFEST_PATH_NOT_UTF8: &str = "revision tree entry name is not valid UTF-8";

const PATH_SEPARATOR: u8 = b'/';
const WINDOWS_PATH_SEPARATOR: u8 = b'\\';
const NUL_BYTE: u8 = b'\0';
const PERCENT_ESCAPE: u8 = b'%';
const HEX_RADIX: u32 = 16;
const CURRENT_DIRECTORY_SEGMENT: &[u8] = b".";
const PARENT_DIRECTORY_SEGMENT: &[u8] = b"..";
const TREE_DEPTH_SEPARATOR: char = '/';

fn hex_digit(byte: u8) -> Option<u32> {
    char::from(byte).to_digit(HEX_RADIX)
}

fn escaped_byte(segment: &[u8]) -> Option<(u8, &[u8])> {
    let (marker, rest) = segment.split_first()?;
    if *marker != PERCENT_ESCAPE {
        return None;
    }
    let (high, rest) = rest.split_first()?;
    let (low, rest) = rest.split_first()?;
    let value = hex_digit(*high)? * HEX_RADIX + hex_digit(*low)?;
    Some((u8::try_from(value).ok()?, rest))
}

fn percent_decoded(segment: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(segment.len());
    let mut remaining = segment;
    while let Some((literal, tail)) = remaining.split_first() {
        match escaped_byte(remaining) {
            Some((byte, unescaped_tail)) => {
                decoded.push(byte);
                remaining = unescaped_tail;
            }
            None => {
                decoded.push(*literal);
                remaining = tail;
            }
        }
    }
    decoded
}

fn is_unsafe_segment(segment: &[u8]) -> bool {
    let decoded = percent_decoded(segment);
    decoded.is_empty()
        || decoded == CURRENT_DIRECTORY_SEGMENT
        || decoded == PARENT_DIRECTORY_SEGMENT
        || decoded.contains(&PATH_SEPARATOR)
        || decoded.contains(&WINDOWS_PATH_SEPARATOR)
        || decoded.contains(&NUL_BYTE)
}

fn repository_relative_path(candidate: &str) -> Result<&Path, Error> {
    let unsafe_segment =
        candidate.as_bytes().split(|byte| *byte == PATH_SEPARATOR).any(is_unsafe_segment);
    let path = Path::new(candidate);
    let unsafe_component =
        path.components().any(|component| !matches!(component, Component::Normal(_)));
    if unsafe_segment || unsafe_component {
        return Err(Error::Validation { reason: PATH_NOT_REPOSITORY_RELATIVE.to_string() });
    }
    Ok(path)
}

fn resolve_agent_setup_symlink(source: &str, target: &str) -> Result<String, Error> {
    let invalid = || Error::Validation { reason: PATH_NOT_REPOSITORY_RELATIVE.to_string() };
    if target.is_empty()
        || target.starts_with('/')
        || target.contains('\\')
        || target.as_bytes().get(1) == Some(&b':')
        || target.contains('\0')
    {
        return Err(invalid());
    }
    let mut parts = source.split('/').collect::<Vec<_>>();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or_else(invalid)?;
            }
            _ => parts.push(part),
        }
    }
    let resolved = parts.join("/");
    repository_relative_path(&resolved)?;
    Ok(resolved)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeCommit {
    pub sha: String,
    pub is_merge: bool,
}

pub struct RevisionBlobSource {
    repository: Repository,
}

impl RevisionBlobSource {
    pub fn open(repo_path: &str) -> Result<Self, Error> {
        Ok(Self { repository: open_repository(repo_path)? })
    }

    pub(crate) fn of(repository: Repository) -> Self {
        Self { repository }
    }

    pub fn review_evidence(
        &self,
        old_oid: &str,
        new_oid: &str,
    ) -> Result<Vec<crate::review_diff::ReviewDiffFileEvidence>, Error> {
        crate::review_diff::evidence_in(&self.repository, old_oid, new_oid)
    }

    pub fn revision(&self, commit_oid: &str) -> Result<RevisionBlobReader<'_>, Error> {
        let tree = resolve_tree(&self.repository, commit_oid)?;
        Ok(RevisionBlobReader { repository: &self.repository, tree })
    }

    pub fn commit_time(&self, commit_oid: &str) -> Result<Option<i64>, Error> {
        match self.repository.find_commit(parse_commit_oid(commit_oid)?) {
            Ok(commit) => Ok(Some(commit.time().seconds())),
            Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(error) => Err(git_err("anchor_source_commit_time", error)),
        }
    }

    pub fn commits_beyond(
        &self,
        hidden_oids: &[&str],
        head_oid: &str,
        limit: usize,
    ) -> Result<Option<Vec<RangeCommit>>, Error> {
        for commit_oid in hidden_oids.iter().chain([&head_oid]) {
            if self.commit_time(commit_oid)?.is_none() {
                return Ok(None);
            }
        }
        let failed = |error: git2::Error| git_err("anchor_source_commits_beyond", error);
        let mut walk = self.repository.revwalk().map_err(failed)?;
        walk.push(parse_commit_oid(head_oid)?).map_err(failed)?;
        for commit_oid in hidden_oids {
            walk.hide(parse_commit_oid(commit_oid)?).map_err(failed)?;
        }
        let mut commits = Vec::new();
        for oid in walk {
            if commits.len() == limit {
                return Ok(None);
            }
            let commit = self.repository.find_commit(oid.map_err(failed)?).map_err(failed)?;
            commits.push(RangeCommit {
                sha: commit.id().to_string(),
                is_merge: commit.parent_count() > 1,
            });
        }
        Ok(Some(commits))
    }

    pub fn is_ancestor(&self, ancestor_oid: &str, descendant_oid: &str) -> Result<bool, Error> {
        reachable_from_head(
            &self.repository,
            parse_commit_oid(descendant_oid)?,
            parse_commit_oid(ancestor_oid)?,
            "anchor_source_is_ancestor",
        )
    }
}

fn parse_commit_oid(commit_oid: &str) -> Result<Oid, Error> {
    crate::validation::parse_oid(commit_oid)
        .map_err(|_| Error::RevisionInvalid { revision: commit_oid.to_owned() })
}

pub struct RevisionBlobReader<'source> {
    repository: &'source Repository,
    tree: Tree<'source>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionTreeListing {
    pub paths: Vec<String>,
    pub truncation: RevisionTreeListingTruncation,
    pub entries_walked: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionTreeListingTruncation {
    Complete,
    EntriesWalkedBudgetExceeded,
    DepthBudgetPruned,
    MatchesBudgetExceeded,
}

impl RevisionBlobReader<'_> {
    pub fn agent_setup_input_bytes(
        &self,
        repo_relative_path: &str,
    ) -> Result<Option<Vec<u8>>, Error> {
        let mut visited = BTreeSet::new();
        self.agent_setup_resolved_bytes(repo_relative_path, &mut visited)
    }

    fn agent_setup_entry(
        &self,
        repo_relative_path: &str,
        visited: &mut BTreeSet<String>,
    ) -> Result<Option<git2::TreeEntry<'static>>, Error> {
        let relative_path = repository_relative_path(repo_relative_path)?;
        if visited.len() >= MAX_AGENT_SETUP_SYMLINK_DEPTH
            || !visited.insert(repo_relative_path.to_owned())
        {
            return Err(Error::Validation { reason: PATH_NOT_REPOSITORY_RELATIVE.to_string() });
        }
        match self.tree.get_path(relative_path) {
            Ok(entry) => Ok(Some(entry)),
            Err(error)
                if matches!(
                    error.code(),
                    git2::ErrorCode::NotFound | git2::ErrorCode::InvalidSpec
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(git_err("agent_setup_input_path", error)),
        }
    }

    fn agent_setup_object(&self, entry: &git2::TreeEntry<'_>) -> Result<git2::Object<'_>, Error> {
        entry.to_object(self.repository).map_err(|error| git_err("agent_setup_input_object", error))
    }

    fn agent_setup_resolved_bytes(
        &self,
        repo_relative_path: &str,
        visited: &mut BTreeSet<String>,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = self.agent_setup_entry(repo_relative_path, visited)? else {
            return Ok(None);
        };
        if !is_blob_mode(entry.filemode()) && entry.filemode() != i32::from(git2::FileMode::Link) {
            return Err(Error::Validation { reason: TREE_ENTRY_NOT_BLOB.to_string() });
        }
        let object = self.agent_setup_object(&entry)?;
        let blob = bounded_agent_setup_blob(&object)?;
        let bytes = if entry.filemode() == i32::from(git2::FileMode::Link) {
            let target = std::str::from_utf8(blob.content())
                .map_err(|_| Error::Validation { reason: MANIFEST_PATH_NOT_UTF8.to_string() })?;
            let resolved = resolve_agent_setup_symlink(repo_relative_path, target)?;
            self.agent_setup_resolved_bytes(&resolved, visited)?
        } else {
            Some(blob.content().to_vec())
        };
        visited.remove(repo_relative_path);
        Ok(bytes)
    }

    pub fn agent_setup_input_sha256(
        &self,
        repo_relative_path: &str,
    ) -> Result<Option<String>, Error> {
        let mut visited = BTreeSet::new();
        self.agent_setup_input_digest(repo_relative_path, &mut visited)
    }

    fn agent_setup_input_digest(
        &self,
        repo_relative_path: &str,
        visited: &mut BTreeSet<String>,
    ) -> Result<Option<String>, Error> {
        let Some(entry) = self.agent_setup_entry(repo_relative_path, visited)? else {
            return Ok(None);
        };
        let kind = if is_blob_mode(entry.filemode()) {
            b"file".as_slice()
        } else if entry.filemode() == i32::from(git2::FileMode::Link) {
            b"symlink".as_slice()
        } else {
            return Err(Error::Validation { reason: TREE_ENTRY_NOT_BLOB.to_string() });
        };
        let object = self.agent_setup_object(&entry)?;
        let blob = bounded_agent_setup_blob(&object)?;
        let mut digest = Sha256::new();
        digest.update(kind);
        digest.update([NUL_BYTE]);
        digest.update(blob.content());
        if kind == b"symlink" {
            let target = std::str::from_utf8(blob.content())
                .map_err(|_| Error::Validation { reason: MANIFEST_PATH_NOT_UTF8.to_string() })?;
            let resolved = resolve_agent_setup_symlink(repo_relative_path, target)?;
            let target_digest =
                self.agent_setup_input_digest(&resolved, visited)?.ok_or_else(|| {
                    Error::Validation { reason: PATH_NOT_REPOSITORY_RELATIVE.to_string() }
                })?;
            digest.update(target_digest.as_bytes());
        }
        visited.remove(repo_relative_path);
        Ok(Some(format!("{:x}", digest.finalize())))
    }

    pub fn list_agent_setup_input_paths(&self) -> Result<RevisionTreeListing, Error> {
        let mut paths = Vec::new();
        let mut visited = 0;
        let mut entries_budget_exceeded = false;
        let mut depth_budget_pruned = false;
        let mut failure = None;
        let walked = self.tree.walk(TreeWalkMode::PreOrder, |root, entry| {
            if root.matches(TREE_DEPTH_SEPARATOR).count() > MAX_MANIFEST_TREE_DEPTH {
                depth_budget_pruned = true;
                return TreeWalkResult::Skip;
            }
            visited += 1;
            if visited > MAX_MANIFEST_TREE_ENTRIES_WALKED {
                entries_budget_exceeded = true;
                return TreeWalkResult::Abort;
            }
            if !is_blob_mode(entry.filemode())
                && entry.filemode() != i32::from(git2::FileMode::Link)
            {
                return TreeWalkResult::Ok;
            }
            let name = match entry.name() {
                Ok(name) => name,
                Err(_) => {
                    failure =
                        Some(Error::Validation { reason: MANIFEST_PATH_NOT_UTF8.to_string() });
                    return TreeWalkResult::Abort;
                }
            };
            let path = format!("{root}{name}");
            if let Err(error) = repository_relative_path(&path) {
                failure = Some(error);
                return TreeWalkResult::Abort;
            }
            paths.push(path);
            TreeWalkResult::Ok
        });
        if let Some(error) = failure {
            return Err(error);
        }
        match walked {
            Ok(()) => {}
            Err(_) if entries_budget_exceeded => {}
            Err(error) => return Err(git_err("agent_setup_input_tree_walk", error)),
        }
        paths.sort();
        let truncation = if entries_budget_exceeded {
            RevisionTreeListingTruncation::EntriesWalkedBudgetExceeded
        } else if depth_budget_pruned {
            RevisionTreeListingTruncation::DepthBudgetPruned
        } else {
            RevisionTreeListingTruncation::Complete
        };
        Ok(RevisionTreeListing { paths, truncation, entries_walked: visited })
    }

    pub fn path_entry_exists(&self, repo_relative_path: &str) -> Result<bool, Error> {
        let relative_path = repository_relative_path(repo_relative_path)?;
        match self.tree.get_path(relative_path) {
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.code(),
                    git2::ErrorCode::NotFound | git2::ErrorCode::InvalidSpec
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(git_err("anchor_source_path_entry", error)),
        }
    }

    pub fn directory_exists(&self, repo_relative_path: &str) -> Result<bool, Error> {
        if repo_relative_path == "." {
            return Ok(true);
        }
        let relative_path = repository_relative_path(repo_relative_path)?;
        match self.tree.get_path(relative_path) {
            Ok(entry) => Ok(entry.kind() == Some(ObjectType::Tree)),
            Err(error)
                if matches!(
                    error.code(),
                    git2::ErrorCode::NotFound | git2::ErrorCode::InvalidSpec
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(git_err("anchor_source_directory", error)),
        }
    }

    pub fn read_blob_text(&self, repo_relative_path: &str) -> Result<Option<String>, Error> {
        self.read_blob_text_bounded(repo_relative_path, MAX_BLOB_TEXT_BYTES).map_err(|error| {
            match error {
                Error::CodeIndexSkipped {
                    reason: shared_errors::CodeIndexSkip::Oversize { .. },
                } => Error::Validation { reason: BLOB_TOO_LARGE.to_owned() },
                error => error,
            }
        })
    }

    pub fn read_blob_text_bounded(
        &self,
        repo_relative_path: &str,
        max_bytes: usize,
    ) -> Result<Option<String>, Error> {
        let Some(entry) = self.blob_entry(repo_relative_path)? else {
            return Ok(None);
        };
        let odb = self.repository.odb().map_err(|error| git_err("anchor_source_odb", error))?;
        let (bytes, _) = odb
            .read_header(entry.id())
            .map_err(|error| git_err("anchor_source_blob_header", error))?;
        if bytes > max_bytes {
            return Err(Error::CodeIndexSkipped {
                reason: shared_errors::CodeIndexSkip::Oversize { bytes, limit: max_bytes },
            });
        }
        let object = entry
            .to_object(self.repository)
            .map_err(|err| git_err("anchor_source_tree_entry_object", err))?;
        let blob = match object.as_blob() {
            Some(blob) => blob,
            None => return Err(Error::Validation { reason: TREE_ENTRY_NOT_BLOB.to_string() }),
        };
        if blob.is_binary() {
            return Ok(None);
        }
        Ok(Some(String::from_utf8_lossy(blob.content()).into_owned()))
    }

    pub fn list_blob_paths_by_name(
        &self,
        file_names: &BTreeSet<String>,
    ) -> Result<RevisionTreeListing, Error> {
        self.list_blob_paths_matching(&|name| file_names.contains(name), MAX_MANIFEST_MATCHES)
    }

    pub fn list_blob_paths_matching(
        &self,
        wanted: &dyn Fn(&str) -> bool,
        limit: usize,
    ) -> Result<RevisionTreeListing, Error> {
        let mut matched_paths = Vec::new();
        let mut visited: usize = 0;
        let mut entries_budget_exceeded = false;
        let mut matches_budget_exceeded = false;
        let mut depth_budget_pruned = false;
        let mut failure: Option<Error> = None;
        let walked = self.tree.walk(TreeWalkMode::PreOrder, |root, entry| {
            if entry.kind() == Some(ObjectType::Tree) {
                match entry.name() {
                    Ok(name) => {
                        if VENDORED_TREE_DIRECTORY_NAMES.contains(&name) {
                            return TreeWalkResult::Skip;
                        }
                    }
                    Err(_) => {
                        failure =
                            Some(Error::Validation { reason: MANIFEST_PATH_NOT_UTF8.to_string() });
                        return TreeWalkResult::Abort;
                    }
                }
            }
            if root.matches(TREE_DEPTH_SEPARATOR).count() > MAX_MANIFEST_TREE_DEPTH {
                depth_budget_pruned = true;
                return TreeWalkResult::Skip;
            }
            visited += 1;
            if visited > MAX_MANIFEST_TREE_ENTRIES_WALKED {
                entries_budget_exceeded = true;
                return TreeWalkResult::Abort;
            }
            if entry.kind() != Some(ObjectType::Blob) {
                return TreeWalkResult::Ok;
            }
            let mode = entry.filemode();
            if !is_blob_mode(mode) {
                return TreeWalkResult::Ok;
            }
            let name = match entry.name() {
                Ok(name) => name,
                Err(_) => {
                    failure =
                        Some(Error::Validation { reason: MANIFEST_PATH_NOT_UTF8.to_string() });
                    return TreeWalkResult::Abort;
                }
            };
            if !wanted(name) {
                return TreeWalkResult::Ok;
            }
            let path = format!("{root}{name}");
            if let Err(error) = repository_relative_path(&path) {
                failure = Some(error);
                return TreeWalkResult::Abort;
            }
            if matched_paths.len() >= limit {
                matches_budget_exceeded = true;
                return TreeWalkResult::Abort;
            }
            matched_paths.push(path);
            TreeWalkResult::Ok
        });
        if let Some(error) = failure {
            return Err(error);
        }
        match walked {
            Ok(()) => {}
            Err(_) if entries_budget_exceeded || matches_budget_exceeded => {}
            Err(err) => return Err(git_err("anchor_source_manifest_tree_walk", err)),
        }
        matched_paths.sort();
        let truncation = if matches_budget_exceeded {
            RevisionTreeListingTruncation::MatchesBudgetExceeded
        } else if entries_budget_exceeded {
            RevisionTreeListingTruncation::EntriesWalkedBudgetExceeded
        } else if depth_budget_pruned {
            RevisionTreeListingTruncation::DepthBudgetPruned
        } else {
            RevisionTreeListingTruncation::Complete
        };
        Ok(RevisionTreeListing { paths: matched_paths, truncation, entries_walked: visited })
    }

    pub fn blob_names_in(&self, directory: &str, suffix: &str) -> Result<Vec<String>, Error> {
        if !self.directory_exists(directory)? {
            return Ok(Vec::new());
        }
        let entry = self
            .tree
            .get_path(repository_relative_path(directory)?)
            .map_err(|error| git_err("anchor_source_directory_entry", error))?;
        let object = entry
            .to_object(self.repository)
            .map_err(|error| git_err("anchor_source_directory_object", error))?;
        let mut names = Vec::new();
        for entry in object.as_tree().into_iter().flat_map(Tree::iter) {
            if is_blob_mode(entry.filemode()) && entry.name_bytes().ends_with(suffix.as_bytes()) {
                let name = entry.name().map_err(|_| Error::Validation {
                    reason: MANIFEST_PATH_NOT_UTF8.to_string(),
                })?;
                names.push(name.to_owned());
            }
        }
        Ok(names)
    }

    fn blob_entry(
        &self,
        repo_relative_path: &str,
    ) -> Result<Option<git2::TreeEntry<'static>>, Error> {
        let relative_path = repository_relative_path(repo_relative_path)?;
        match self.tree.get_path(relative_path) {
            Ok(entry) => Ok(is_blob_mode(entry.filemode()).then_some(entry)),
            Err(err)
                if matches!(
                    err.code(),
                    git2::ErrorCode::NotFound | git2::ErrorCode::InvalidSpec
                ) =>
            {
                Ok(None)
            }
            Err(err) => Err(git_err("anchor_source_manifest_blob_path", err)),
        }
    }

    pub fn blob_oid(&self, repo_relative_path: &str) -> Result<Option<String>, Error> {
        Ok(self.blob_entry(repo_relative_path)?.map(|entry| entry.id().to_string()))
    }

    pub fn read_blob_bytes(&self, repo_relative_path: &str) -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = self.blob_entry(repo_relative_path)? else {
            return Ok(None);
        };
        let object = entry
            .to_object(self.repository)
            .map_err(|err| git_err("anchor_source_manifest_blob_object", err))?;
        let blob = match object.as_blob() {
            Some(blob) => blob,
            None => return Err(Error::Validation { reason: TREE_ENTRY_NOT_BLOB.to_string() }),
        };
        if blob.content().len() > MAX_MANIFEST_BLOB_BYTES {
            return Err(Error::Validation { reason: MANIFEST_BLOB_TOO_LARGE.to_string() });
        }
        Ok(Some(blob.content().to_vec()))
    }
}

fn bounded_agent_setup_blob<'a, 'r>(
    object: &'a git2::Object<'r>,
) -> Result<&'a git2::Blob<'r>, Error> {
    let blob = object
        .as_blob()
        .ok_or_else(|| Error::Validation { reason: TREE_ENTRY_NOT_BLOB.to_string() })?;
    if blob.content().len() > MAX_AGENT_SETUP_INPUT_BYTES {
        return Err(Error::Validation { reason: BLOB_TOO_LARGE.to_string() });
    }
    Ok(blob)
}
