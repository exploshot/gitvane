use std::path::Path;

use git2::{ErrorCode, ObjectType, Pathspec, PathspecFlags, Tree, TreeWalkMode, TreeWalkResult};
use regex::bytes::RegexBuilder;
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::file_inspection::{MAX_FILE_BYTES, entry, refused, tracked_files, utf8_path};
use crate::object_inspection::kind_name;
use crate::repository::{git_err, open_repository};
use crate::revision::revparse_checked;
use crate::validation::validated_diff_path;
use crate::working_file::{WorkingImageInspection, inspect_working_image};

const OPERATION: &str = "tree_search";
pub const MAX_TREE_ENTRIES: usize = 100_000;
pub const MAX_GREP_MATCHES: usize = 10_000;
pub const MAX_GREP_PATTERN_BYTES: usize = 4096;
const MAX_GREP_LINE_BYTES: usize = 4096;
const MAX_GREP_SCAN_BYTES: usize = 256 * 1024 * 1024;
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;
const BINARY_PROBE_BYTES: usize = 8000;
const TREE_TOO_LARGE: &str = "tree exceeds the entry limit";
const INVALID_PATTERN: &str = "search pattern is invalid";
const DIRECTORY_SEPARATOR: char = '/';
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
    pub lines_truncated: bool,
    pub truncated: bool,
}

fn revision_tree<'repo>(
    repo: &'repo git2::Repository,
    revision: &str,
) -> Result<Tree<'repo>, Error> {
    revparse_checked(repo, revision)?.peel_to_tree().map_err(|error| match error.code() {
        ErrorCode::Peel => Error::RevisionNotCommit { revision: revision.to_owned() },
        _ => git_err(OPERATION, error),
    })
}

fn tree_entry(entry: &git2::TreeEntry<'_>, path: String) -> Result<TreeEntry, Error> {
    let oid = entry.id().to_string();
    Ok(TreeEntry {
        mode: format!("{:06o}", entry.filemode()),
        kind: kind_name(entry.kind(), &oid)?.to_owned(),
        oid,
        path,
    })
}

fn collect_entries(
    tree: &Tree<'_>,
    prefix: &str,
    recursive: bool,
) -> Result<Vec<TreeEntry>, Error> {
    let mut found = Vec::new();
    let mut exceeded = false;
    let mut collect = |root: &str, item: &git2::TreeEntry<'_>| {
        if found.len() >= MAX_TREE_ENTRIES {
            exceeded = true;
            return false;
        }
        found.push((format!("{prefix}{root}"), item.to_owned()));
        true
    };
    if recursive {
        let walked = tree.walk(TreeWalkMode::PreOrder, |root, item| {
            if item.kind() == Some(ObjectType::Tree) || collect(root, item) {
                TreeWalkResult::Ok
            } else {
                TreeWalkResult::Abort
            }
        });
        if !exceeded {
            walked.map_err(|error| git_err(OPERATION, error))?;
        }
    } else {
        for item in tree.iter() {
            if !collect("", &item) {
                break;
            }
        }
    }
    if exceeded {
        return Err(refused(prefix, TREE_TOO_LARGE));
    }
    found
        .into_iter()
        .map(|(root, item)| {
            let path = format!("{root}{}", utf8_path(item.name_bytes())?);
            tree_entry(&item, path)
        })
        .collect()
}

pub fn list_tree(
    repo_path: &str,
    revision: &str,
    path: Option<&str>,
    recursive: bool,
) -> Result<Vec<TreeEntry>, Error> {
    let repo = open_repository(repo_path)?;
    let root = revision_tree(&repo, revision)?;
    let Some(path) = path else { return collect_entries(&root, "", recursive) };
    let trimmed = path.trim_end_matches(DIRECTORY_SEPARATOR);
    let found = entry(&root, &validated_diff_path(trimmed)?)?.ok_or_else(|| {
        Error::RevisionFileNotFound { revision: revision.to_owned(), path: path.to_owned() }
    })?;
    if found.kind() != Some(ObjectType::Tree) {
        return Ok(vec![tree_entry(&found, trimmed.to_owned())?]);
    }
    let subtree = repo.find_tree(found.id()).map_err(|error| git_err(OPERATION, error))?;
    collect_entries(&subtree, &format!("{trimmed}{DIRECTORY_SEPARATOR}"), recursive)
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
    for (index, raw) in content.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let line = match raw.strip_suffix(b"\n") {
            Some(stripped) => stripped,
            None => raw,
        };
        if !pattern.is_match(line) {
            continue;
        }
        if report.matches.len() >= MAX_GREP_MATCHES {
            report.truncated = true;
            return;
        }
        let cut = line.len().min(MAX_GREP_LINE_BYTES);
        report.lines_truncated |= cut < line.len();
        report.matches.push(GrepMatch {
            path: path.to_owned(),
            line: index + 1,
            text: String::from_utf8_lossy(&line[..cut]).into_owned(),
        });
    }
}

fn blob_content(repo: &git2::Repository, id: git2::Oid) -> Result<Option<Vec<u8>>, Error> {
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let (size, _) = odb.read_header(id).map_err(|error| git_err(OPERATION, error))?;
    if size > MAX_FILE_BYTES {
        return Ok(None);
    }
    let blob = repo.find_blob(id).map_err(|error| git_err(OPERATION, error))?;
    Ok(Some(blob.content().to_vec()))
}

fn working_content(repo: &git2::Repository, path: &str) -> Result<Option<Vec<u8>>, Error> {
    match inspect_working_image(repo, path)? {
        WorkingImageInspection::Ready(inspection) => Ok(Some(inspection.bytes)),
        WorkingImageInspection::TooLarge { .. } | WorkingImageInspection::Unavailable(_) => {
            Ok(None)
        }
    }
}

pub fn grep_tree(
    repo_path: &str,
    pattern: &str,
    revision: Option<&str>,
    pathspecs: &[String],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<GrepReport, Error> {
    if pattern.is_empty() || pattern.len() > MAX_GREP_PATTERN_BYTES {
        return Err(Error::Validation { reason: INVALID_PATTERN.to_owned() });
    }
    let compiled = RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|error| Error::Validation { reason: format!("{INVALID_PATTERN}: {error}") })?;
    let repo = open_repository(repo_path)?;
    let spec = Pathspec::new(pathspecs).map_err(|error| git_err(OPERATION, error))?;
    let mut report = GrepReport {
        matches: Vec::new(),
        skipped_files: 0,
        lines_truncated: false,
        truncated: false,
    };
    let mut scanned = 0;
    for file in tracked_files(&repo, revision)? {
        checkpoint()?;
        let selected = spec.matches_path(
            Path::new(&*String::from_utf8_lossy(&file.path)),
            PathspecFlags::USE_CASE,
        );
        if !selected || !BLOB_MODES.contains(&file.mode) {
            continue;
        }
        if report.matches.len() >= MAX_GREP_MATCHES || scanned >= MAX_GREP_SCAN_BYTES {
            report.truncated = true;
            break;
        }
        let path = utf8_path(&file.path)?;
        let content = match revision {
            Some(_) => blob_content(&repo, file.id)?,
            None => working_content(&repo, &path)?,
        };
        match content {
            Some(bytes) => {
                scanned += bytes.len();
                search_lines(&path, &bytes, &compiled, &mut report);
            }
            None => report.skipped_files += 1,
        }
    }
    Ok(report)
}
