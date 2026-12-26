use std::path::Path;

use git2::{AttrCheckFlags, AttrValue, ObjectType, Oid, Pathspec, PathspecFlags, Repository, Tree};
use regex::bytes::RegexBuilder;
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::file_inspection::{
    entry, refused, revision_tree, tracked_files, utf8_path, walk_entries,
};
use crate::object_inspection::kind_name;
use crate::path_identity;
use crate::repository::{git_err, open_repository};
use crate::validation::validated_diff_path;
use crate::working_file::{
    MAX_EDIT_BYTES, WorkingImageInspection, inspect_working_image_at, working_root,
};

const OPERATION: &str = "tree_search";
pub const MAX_TREE_ENTRIES: usize = 100_000;
pub const MAX_GREP_MATCHES: usize = 10_000;
const MAX_GREP_LINE_BYTES: usize = 4096;
const MAX_GREP_SCAN_BYTES: usize = 256 * 1024 * 1024;
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;
const BINARY_PROBE_BYTES: usize = 8000;
const CONVERTER_ATTRIBUTES: [&str; 2] = ["filter", "working-tree-encoding"];
pub(crate) const TREE_TOO_LARGE: &str = "tree exceeds the entry limit";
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

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrepReport {
    pub matches: Vec<GrepMatch>,
    pub skipped_files: u32,
    pub lines_truncated: bool,
    pub truncated: bool,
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

pub(crate) fn collect_entries<'repo>(
    repo: &'repo Repository,
    tree: &Tree<'repo>,
    prefix: &[u8],
    recursive: bool,
) -> Result<Vec<TreeEntry>, Error> {
    walk_entries(
        repo,
        tree,
        recursive,
        MAX_TREE_ENTRIES,
        OPERATION,
        refused(&String::from_utf8_lossy(prefix), TREE_TOO_LARGE),
        |path, item| tree_entry(item, path_identity::encode(&[prefix, path].concat())),
    )?
    .into_iter()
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
    let Some(path) = path else { return collect_entries(&repo, &root, &[], recursive) };
    let trimmed = path.trim_end_matches(DIRECTORY_SEPARATOR);
    let found = entry(&root, &validated_diff_path(trimmed)?)?.ok_or_else(|| {
        Error::RevisionFileNotFound { revision: revision.to_owned(), path: path.to_owned() }
    })?;
    let lists_contents = recursive || path.ends_with(DIRECTORY_SEPARATOR);
    if found.kind() != Some(ObjectType::Tree) || !lists_contents {
        return Ok(vec![tree_entry(&found, trimmed.to_owned())?]);
    }
    let subtree = repo.find_tree(found.id()).map_err(|error| git_err(OPERATION, error))?;
    let mut prefix = path_identity::decode(trimmed)?;
    prefix.extend(DIRECTORY_SEPARATOR.to_string().into_bytes());
    collect_entries(&repo, &subtree, &prefix, recursive)
}

fn search_lines(
    path: &str,
    content: &[u8],
    pattern: &regex::bytes::Regex,
    report: &mut GrepReport,
) {
    for (index, raw) in content.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let line = &raw[..raw.len() - usize::from(raw.ends_with(b"\n"))];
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

pub fn working_blob_oid(repo_path: &str, file: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let root = working_root(&repo)?;
    let content = match working_content(&root, file) {
        Ok(Some(content)) => content,
        Ok(None) | Err(Error::WorkingFile { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let relative = Path::new(file);
    let stored = if names_a_converter(&repo, relative)? {
        content
    } else {
        repo.filter_to_odb(relative, &content).map_err(|error| git_err(OPERATION, error))?
    };
    Oid::hash_object_ext(ObjectType::Blob, &stored, repo.object_format())
        .map(|id| Some(id.to_string()))
        .map_err(|error| git_err(OPERATION, error))
}

pub fn working_line_count(repo_path: &str, file: &str) -> Result<Option<usize>, Error> {
    let repo = open_repository(repo_path)?;
    let root = working_root(&repo)?;
    match working_content(&root, file) {
        Ok(content) => {
            Ok(content.map(|bytes| bytes.split_inclusive(|byte| *byte == b'\n').count()))
        }
        Err(Error::WorkingFile { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn names_a_converter(repo: &Repository, path: &Path) -> Result<bool, Error> {
    for attribute in CONVERTER_ATTRIBUTES {
        let value = repo
            .get_attr_bytes(path, attribute, AttrCheckFlags::FILE_THEN_INDEX)
            .map_err(|error| git_err(OPERATION, error))?;
        if !matches!(AttrValue::from_bytes(value), AttrValue::False | AttrValue::Unspecified) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn working_content(root: &Path, path: &str) -> Result<Option<Vec<u8>>, Error> {
    match inspect_working_image_at(root, path) {
        Ok(WorkingImageInspection::Ready(inspection)) => Ok(Some(inspection.bytes)),
        Ok(WorkingImageInspection::TooLarge { .. } | WorkingImageInspection::Unavailable(_)) => {
            Ok(None)
        }
        Err(
            Error::WorkingFileStale { .. }
            | Error::WorkingFileUnsupported { .. }
            | Error::Validation { .. },
        ) => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TreeScan {
    pub skipped_files: u32,
    pub truncated: bool,
    files: usize,
    bytes: usize,
}

pub fn scan_tree(
    repo_path: &str,
    revision: Option<&str>,
    pathspecs: &[String],
    scan: &mut TreeScan,
    select: &dyn Fn(&str) -> bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    visit: &mut dyn FnMut(&str, &[u8]) -> bool,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let spec = Pathspec::new(pathspecs).map_err(|error| git_err(OPERATION, error))?;
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let root = if revision.is_some() { None } else { Some(working_root(&repo)?) };
    let mut position = 0;
    for file in tracked_files(&repo, revision)? {
        checkpoint()?;
        let matched = spec.matches_path(
            Path::new(&*String::from_utf8_lossy(&file.path)),
            PathspecFlags::USE_CASE,
        );
        if !matched || !BLOB_MODES.contains(&file.mode) {
            continue;
        }
        position += 1;
        if position <= scan.files {
            continue;
        }
        if scan.bytes >= MAX_GREP_SCAN_BYTES {
            scan.truncated = true;
            break;
        }
        let path = match utf8_path(&file.path) {
            Ok(path) => path,
            Err(Error::FileInspectionRefused { .. }) => {
                scan.skipped_files += 1;
                scan.files = position;
                continue;
            }
            Err(error) => return Err(error),
        };
        if !select(&path) {
            scan.files = position;
            continue;
        }
        let content = match &root {
            None => {
                let (size, _) =
                    odb.read_header(file.id).map_err(|error| git_err(OPERATION, error))?;
                if size > MAX_EDIT_BYTES {
                    None
                } else {
                    let blob =
                        repo.find_blob(file.id).map_err(|error| git_err(OPERATION, error))?;
                    Some(blob.content().to_vec())
                }
            }
            Some(root) => working_content(root, &path)?,
        };
        scan.files = position;
        match content {
            Some(bytes) => {
                scan.bytes += bytes.len();
                if bytes.iter().take(BINARY_PROBE_BYTES).any(|byte| *byte == 0) {
                    scan.skipped_files += 1;
                } else if !visit(&path, &bytes) {
                    scan.truncated = true;
                    break;
                }
            }
            None => scan.skipped_files += 1,
        }
    }
    Ok(())
}

pub fn grep_tree(
    repo_path: &str,
    pattern: &str,
    revision: Option<&str>,
    pathspecs: &[String],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<GrepReport, Error> {
    let compiled = RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|error| Error::Validation { reason: format!("{INVALID_PATTERN}: {error}") })?;
    let mut report = GrepReport::default();
    let mut scan = TreeScan::default();
    let select = |_: &str| true;
    scan_tree(
        repo_path,
        revision,
        pathspecs,
        &mut scan,
        &select,
        checkpoint,
        &mut |path, bytes| {
            if report.matches.len() >= MAX_GREP_MATCHES {
                return false;
            }
            search_lines(path, bytes, &compiled, &mut report);
            true
        },
    )?;
    report.skipped_files += scan.skipped_files;
    report.truncated |= scan.truncated;
    Ok(report)
}
