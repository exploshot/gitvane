use std::path::Path;

use git2::{ObjectType, Pathspec, PathspecFlags, Repository, Tree, TreeWalkMode, TreeWalkResult};
use regex::bytes::RegexBuilder;
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::object_inspection::{MAX_OBJECT_BYTES, OBJECT_TOO_LARGE, kind_name, refused, utf8_path};
use crate::repository::{git_err, open_repository};
use crate::revision::revparse_checked;
use crate::validation::validated_diff_path;

const OPERATION: &str = "tree_search";
const MAX_TREE_ENTRIES: usize = 100_000;
const MAX_GREP_MATCHES: usize = 10_000;
const MAX_GREP_LINE_BYTES: usize = 4096;
const MAX_PATTERN_BYTES: usize = 4096;
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;
const BINARY_PROBE_BYTES: usize = 8000;
const TREE_TOO_LARGE: &str = "tree exceeds the entry limit";
const INVALID_PATTERN: &str = "search pattern is invalid";
const NO_WORKING_TREE: &str = "repository has no working tree";
const MISSING_PATH: &str = "path is absent at this revision";
const DIRECTORY_SEPARATOR: &str = "/";
const BLOB_MODES: [i32; 2] = [0o100644, 0o100755];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeEntry {
    pub mode: String,
    pub kind: String,
    pub oid: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrepMatch {
    pub path: String,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrepReport {
    pub matches: Vec<GrepMatch>,
    pub skipped_files: u32,
    pub truncated: bool,
}

fn io_err(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn subtree<'repo>(
    repo: &'repo Repository,
    root: Tree<'repo>,
    path: Option<&str>,
    revision: &str,
) -> Result<Tree<'repo>, Error> {
    let Some(path) = path else { return Ok(root) };
    let relative = validated_diff_path(path.trim_end_matches(DIRECTORY_SEPARATOR))?;
    let entry = root.get_path(&relative).map_err(|_| Error::RevisionFileNotFound {
        revision: revision.to_owned(),
        path: path.to_owned(),
    })?;
    entry
        .to_object(repo)
        .and_then(|object| object.peel_to_tree())
        .map_err(|_| refused(path, MISSING_PATH))
}

fn revision_tree<'repo>(repo: &'repo Repository, revision: &str) -> Result<Tree<'repo>, Error> {
    revparse_checked(repo, revision)?
        .peel_to_tree()
        .map_err(|_| Error::RevisionNotCommit { revision: revision.to_owned() })
}

pub fn list_tree(
    repo_path: &str,
    revision: &str,
    path: Option<&str>,
    recursive: bool,
) -> Result<Vec<TreeEntry>, Error> {
    let repo = open_repository(repo_path)?;
    let tree = subtree(&repo, revision_tree(&repo, revision)?, path, revision)?;
    let prefix = match path {
        Some(value) => {
            format!("{}{DIRECTORY_SEPARATOR}", value.trim_end_matches(DIRECTORY_SEPARATOR))
        }
        None => String::new(),
    };
    let mut entries = Vec::new();
    let mut failure = None;
    let mut record = |root: &str, entry: &git2::TreeEntry<'_>| -> Result<(), Error> {
        if entries.len() >= MAX_TREE_ENTRIES {
            return Err(refused(root, TREE_TOO_LARGE));
        }
        entries.push(TreeEntry {
            mode: format!("{:06o}", entry.filemode()),
            kind: kind_name(entry.kind(), &entry.id().to_string())?.to_owned(),
            oid: entry.id().to_string(),
            path: format!("{prefix}{root}{}", utf8_path(entry.name_bytes())?),
        });
        Ok(())
    };
    if recursive {
        let walked = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
            if entry.kind() == Some(ObjectType::Tree) {
                return TreeWalkResult::Ok;
            }
            match record(root, entry) {
                Ok(()) => TreeWalkResult::Ok,
                Err(error) => {
                    failure = Some(error);
                    TreeWalkResult::Abort
                }
            }
        });
        if let Some(error) = failure {
            return Err(error);
        }
        walked.map_err(|error| git_err(OPERATION, error))?;
    } else {
        tree.iter().try_for_each(|entry| record("", &entry))?;
    }
    Ok(entries)
}

fn search_lines(
    path: &str,
    content: &[u8],
    pattern: &regex::bytes::Regex,
    report: &mut GrepReport,
) {
    if content.iter().take(BINARY_PROBE_BYTES).any(|byte| *byte == 0) {
        report.skipped_files += 1;
        return;
    }
    for (index, line) in content.split(|byte| *byte == b'\n').enumerate() {
        if !pattern.is_match(line) {
            continue;
        }
        if report.matches.len() >= MAX_GREP_MATCHES {
            report.truncated = true;
            return;
        }
        let cut = line.len().min(MAX_GREP_LINE_BYTES);
        report.truncated |= cut < line.len();
        report.matches.push(GrepMatch {
            path: path.to_owned(),
            line: index + 1,
            text: String::from_utf8_lossy(&line[..cut]).into_owned(),
        });
    }
}

fn working_content(repo: &Repository, path: &str) -> Result<Option<Vec<u8>>, Error> {
    let workdir =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKING_TREE.to_owned() })?;
    let full = workdir.join(validated_diff_path(path)?);
    let metadata = match std::fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_err(error)),
    };
    if !metadata.is_file() {
        return Ok(None);
    }
    if metadata.len() > MAX_OBJECT_BYTES as u64 {
        return Err(refused(path, OBJECT_TOO_LARGE));
    }
    std::fs::read(&full).map(Some).map_err(io_err)
}

pub fn grep_tree(
    repo_path: &str,
    pattern: &str,
    revision: Option<&str>,
    pathspecs: &[String],
) -> Result<GrepReport, Error> {
    if pattern.is_empty() || pattern.len() > MAX_PATTERN_BYTES {
        return Err(Error::Validation { reason: INVALID_PATTERN.to_owned() });
    }
    let compiled = RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|error| Error::Validation { reason: format!("{INVALID_PATTERN}: {error}") })?;
    let repo = open_repository(repo_path)?;
    let spec = Pathspec::new(pathspecs).map_err(|error| git_err(OPERATION, error))?;
    let selected = |path: &str| spec.matches_path(Path::new(path), PathspecFlags::USE_CASE);
    let mut report = GrepReport { matches: Vec::new(), skipped_files: 0, truncated: false };
    if let Some(revision) = revision {
        let tree = revision_tree(&repo, revision)?;
        let mut blobs = Vec::new();
        tree.walk(TreeWalkMode::PreOrder, |root, entry| {
            if entry.kind() == Some(ObjectType::Blob) && BLOB_MODES.contains(&entry.filemode()) {
                blobs.push((root.to_owned(), entry.name_bytes().to_vec(), entry.id()));
            }
            TreeWalkResult::Ok
        })
        .map_err(|error| git_err(OPERATION, error))?;
        for (root, name, oid) in blobs {
            let path = format!("{root}{}", utf8_path(&name)?);
            if !selected(&path) {
                continue;
            }
            let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
            if blob.size() > MAX_OBJECT_BYTES {
                report.skipped_files += 1;
                continue;
            }
            search_lines(&path, blob.content(), &compiled, &mut report);
        }
    } else {
        let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
        for entry in index.iter() {
            let path = utf8_path(&entry.path)?;
            if !selected(&path) {
                continue;
            }
            match working_content(&repo, &path)? {
                Some(content) => search_lines(&path, &content, &compiled, &mut report),
                None => report.skipped_files += 1,
            }
        }
    }
    Ok(report)
}
