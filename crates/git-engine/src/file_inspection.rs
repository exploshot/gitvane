use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use git2::{
    BlameOptions, Delta, DiffOptions, ErrorCode, ObjectType, Oid, Pathspec, PathspecFlags,
    Repository, Sort, Tree,
};
use shared_errors::Error;
use shared_types::{FileBlame, FileBlameLine, FileHistoryEntry};

use crate::repository::{git_err, open_repository};
use crate::revision::revparse_peeled;
use crate::validation::validated_diff_path;

const OPERATION: &str = "file_inspection";
const REGULAR_FILE_MODE: i32 = 0o100644;
const EXECUTABLE_FILE_MODE: i32 = 0o100755;
pub(crate) const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_HISTORY_COMMITS: usize = 10_000;
const MAX_BLAME_LINES: usize = 10_000;
const DEFAULT_REVISION: &str = "HEAD";
pub(crate) const LARGE_FILE: &str = "file exceeds the inspection size limit";
const BINARY_FILE: &str = "binary file cannot be inspected";
const MISSING_FILE: &str = "path is absent at this revision";
const HISTORY_LIMIT: &str = "file history exceeds the commit limit";
const NON_UTF8_PATH: &str = "tracked path is not UTF-8";
const INVALID_TEXT: &str = "file is not UTF-8 text";
const LINE_MISSING: &str = "blame line is missing";
const TOO_MANY_LINES: &str = "it has more than 10,000 lines, so GitVane does not show who changed each line; its history shows the changes";
const MAX_TRACKED_FILES: usize = 1_000_000;
const TOO_MANY_FILES: &str = "repository has too many tracked files";
const REPOSITORY_ROOT: &str = ".";

pub(crate) fn refused(path: &str, reason: &'static str) -> Error {
    Error::FileInspectionRefused { path: path.to_owned(), reason }
}

pub(crate) fn utf8_path(raw: &[u8]) -> Result<String, Error> {
    std::str::from_utf8(raw)
        .map(str::to_owned)
        .map_err(|_| refused(&String::from_utf8_lossy(raw), NON_UTF8_PATH))
}

pub(crate) fn entry<'tree>(
    tree: &'tree Tree<'_>,
    path: &Path,
) -> Result<Option<git2::TreeEntry<'tree>>, Error> {
    match tree.get_path(path) {
        Ok(entry) => Ok(Some(entry)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn text_at(
    repo: &Repository,
    tree: &Tree<'_>,
    path: &Path,
    display: &str,
) -> Result<Vec<u8>, Error> {
    let item = entry(tree, path)?.ok_or_else(|| refused(display, MISSING_FILE))?;
    if item.filemode() != REGULAR_FILE_MODE && item.filemode() != EXECUTABLE_FILE_MODE {
        return Err(refused(display, BINARY_FILE));
    }
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let (size, kind) = odb.read_header(item.id()).map_err(|error| git_err(OPERATION, error))?;
    if kind != ObjectType::Blob {
        return Err(refused(display, BINARY_FILE));
    }
    if size > MAX_FILE_BYTES {
        return Err(refused(display, LARGE_FILE));
    }
    let blob = repo.find_blob(item.id()).map_err(|error| git_err(OPERATION, error))?;
    if blob.is_binary() || blob.content().contains(&0) {
        return Err(refused(display, BINARY_FILE));
    }
    std::str::from_utf8(blob.content()).map_err(|_| refused(display, INVALID_TEXT))?;
    Ok(blob.content().to_vec())
}

fn revision_commit<'repo>(
    repo: &'repo Repository,
    revision: Option<&str>,
) -> Result<git2::Commit<'repo>, Error> {
    let selected = revision.map_or(DEFAULT_REVISION, |value| value);
    repo.find_commit(revparse_peeled(repo, selected, ObjectType::Commit)?.id())
        .map_err(|error| git_err(OPERATION, error))
}

fn parent_path(
    repo: &Repository,
    origin: &git2::Commit<'_>,
    path: &str,
) -> Result<Option<String>, Error> {
    if origin.parent_count() == 0 {
        return Ok(None);
    }
    let parent = origin.parent(0).map_err(|error| git_err(OPERATION, error))?;
    let tree = parent.tree().map_err(|error| git_err(OPERATION, error))?;
    let relative = validated_diff_path(path)?;
    if entry(&tree, &relative)?.is_some() {
        return Ok(Some(path.to_owned()));
    }
    let diff = history_diff(
        repo,
        Some(&tree),
        &origin.tree().map_err(|error| git_err(OPERATION, error))?,
    )?;
    Ok(diff.deltas().find_map(|delta| {
        if delta.status() == Delta::Renamed
            && delta.new_file().path_bytes() == Some(relative.as_os_str().as_encoded_bytes())
        {
            delta.old_file().path_bytes().map(crate::path_identity::encode)
        } else {
            None
        }
    }))
}

fn history_diff<'repo>(
    repo: &'repo Repository,
    parent: Option<&Tree<'_>>,
    current: &Tree<'_>,
) -> Result<git2::Diff<'repo>, Error> {
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true);
    let mut diff = repo
        .diff_tree_to_tree(parent, Some(current), Some(&mut options))
        .map_err(|error| git_err(OPERATION, error))?;
    crate::diff::detect_tree_renames(&mut diff)?;
    Ok(diff)
}

pub fn file_history(
    repo_path: &str,
    path: &str,
    revision: Option<&str>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<FileHistoryEntry>, Error> {
    file_history_with_index(repo_path, path, revision, None, checkpoint)
}

pub(crate) struct TrackedFile {
    pub path: Vec<u8>,
    pub id: git2::Oid,
    pub mode: i32,
}

pub(crate) fn revision_tree<'repo>(
    repo: &'repo Repository,
    revision: &str,
) -> Result<git2::Tree<'repo>, Error> {
    repo.find_tree(revparse_peeled(repo, revision, ObjectType::Tree)?.id())
        .map_err(|error| git_err(OPERATION, error))
}

pub(crate) fn walk_entries<'repo, T>(
    repo: &'repo Repository,
    tree: &Tree<'repo>,
    recursive: bool,
    limit: usize,
    operation: &'static str,
    overflow: Error,
    mut map: impl FnMut(&[u8], &git2::TreeEntry<'_>) -> T,
) -> Result<Vec<T>, Error> {
    let mut found = Vec::new();
    let mut pending = vec![(tree.clone(), Vec::new(), 0)];
    while let Some((current, directory, index)) = pending.pop() {
        let Some(item) = current.get(index) else { continue };
        let path = [directory.as_slice(), item.name_bytes()].concat();
        let below = if recursive && item.kind() == Some(ObjectType::Tree) {
            let subtree = repo.find_tree(item.id()).map_err(|error| git_err(operation, error))?;
            Some((subtree, [path.as_slice(), b"/"].concat(), 0))
        } else if found.len() == limit {
            return Err(overflow);
        } else {
            found.push(map(&path, &item));
            None
        };
        drop(item);
        pending.push((current, directory, index + 1));
        pending.extend(below);
    }
    Ok(found)
}

pub(crate) fn tracked_files(
    repo: &Repository,
    revision: Option<&str>,
) -> Result<Vec<TrackedFile>, Error> {
    let too_many = refused(REPOSITORY_ROOT, TOO_MANY_FILES);
    if let Some(revision) = revision {
        return walk_entries(
            repo,
            &revision_tree(repo, revision)?,
            true,
            MAX_TRACKED_FILES,
            OPERATION,
            too_many,
            |path, entry| TrackedFile {
                path: path.to_vec(),
                id: entry.id(),
                mode: entry.filemode(),
            },
        );
    }
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    if index.len() > MAX_TRACKED_FILES {
        return Err(too_many);
    }
    let mut files: Vec<_> = index
        .iter()
        .map(|entry| TrackedFile { path: entry.path, id: entry.id, mode: entry.mode as i32 })
        .collect();
    files.dedup_by(|later, earlier| later.path == earlier.path);
    Ok(files)
}

pub fn list_files(
    repo_path: &str,
    revision: Option<&str>,
    pathspecs: &[String],
) -> Result<Vec<String>, Error> {
    let repo = open_repository(repo_path)?;
    let pathspec = Pathspec::new(pathspecs).map_err(|error| git_err(OPERATION, error))?;
    let mut selected = BTreeSet::new();
    for file in tracked_files(&repo, revision)?.iter().filter(|file| {
        pathspec
            .matches_path(Path::new(&*String::from_utf8_lossy(&file.path)), PathspecFlags::USE_CASE)
    }) {
        selected.insert(crate::path_identity::encode(&file.path));
    }
    Ok(selected.into_iter().collect())
}

pub fn file_at_revision(repo_path: &str, revision: &str, path: &str) -> Result<Vec<u8>, Error> {
    let selected_path = validated_diff_path(path)?;
    let repo = open_repository(repo_path)?;
    let selected = revision_commit(&repo, Some(revision))?;
    let tree = selected.tree().map_err(|error| git_err(OPERATION, error))?;
    if entry(&tree, &selected_path)?.is_none() {
        return Err(Error::RevisionFileNotFound {
            revision: revision.to_owned(),
            path: path.to_owned(),
        });
    }
    text_at(&repo, &tree, &selected_path, path)
}

pub fn file_history_with_index(
    repo_path: &str,
    path: &str,
    revision: Option<&str>,
    indexed_commits: Option<&[String]>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<FileHistoryEntry>, Error> {
    let selected_path = validated_diff_path(path)?;
    checkpoint()?;
    let repo = open_repository(repo_path)?;
    let selected = revision_commit(&repo, revision)?;
    let tree = selected.tree().map_err(|error| git_err(OPERATION, error))?;
    let mut seen = entry(&tree, &selected_path)?.is_some();
    if seen {
        text_at(&repo, &tree, &selected_path, path)?;
    }
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME).map_err(|error| git_err(OPERATION, error))?;
    walk.push(selected.id()).map_err(|error| git_err(OPERATION, error))?;
    let selected_sha = selected.id().to_string();
    let indexed = indexed_commits
        .filter(|commits| commits.iter().any(|sha| sha == &selected_sha))
        .map(|commits| {
            commits
                .iter()
                .map(|sha| {
                    crate::validation::parse_repository_oid(&repo, sha)
                        .map_err(|error| git_err(OPERATION, error))
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?;
    let commits: Box<dyn Iterator<Item = Result<Oid, Error>> + '_> = match indexed {
        Some(commits) => Box::new(commits.into_iter().map(Ok)),
        None => Box::new(walk.map(|oid| oid.map_err(|error| git_err(OPERATION, error)))),
    };
    let mut paths = HashMap::from([(selected.id(), BTreeSet::from([path.to_owned()]))]);
    let mut history = Vec::new();
    for oid in commits {
        checkpoint()?;
        let oid = oid?;
        let Some(current_paths) = paths.remove(&oid) else { continue };
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        let tree = commit.tree().map_err(|error| git_err(OPERATION, error))?;
        let mut parents = Vec::new();
        for parent in commit.parents() {
            let parent_tree = parent.tree().map_err(|error| git_err(OPERATION, error))?;
            parents.push((parent, parent_tree));
        }
        for current_path in current_paths {
            let relative = validated_diff_path(&current_path)?;
            let current_entry = entry(&tree, &relative)?;
            let current_identity = current_entry.as_ref().map(|item| (item.id(), item.filemode()));
            let mut selected_change = None;
            if parents.is_empty() && current_identity.is_some() {
                selected_change = Some((None, None));
            }
            for (parent, parent_tree) in &parents {
                let parent_entry = entry(parent_tree, &relative)?;
                let parent_identity =
                    parent_entry.as_ref().map(|item| (item.id(), item.filemode()));
                let changed = parent_identity != current_identity;
                let previous_path =
                    if changed && current_identity.is_some() && parent_identity.is_none() {
                        let diff = history_diff(&repo, Some(parent_tree), &tree)?;
                        diff.deltas().find_map(|delta| {
                            if delta.status() == Delta::Renamed
                                && delta.new_file().path_bytes()
                                    == Some(relative.as_os_str().as_encoded_bytes())
                            {
                                delta.old_file().path_bytes().map(crate::path_identity::encode)
                            } else {
                                None
                            }
                        })
                    } else {
                        None
                    };
                if changed && selected_change.is_none() {
                    selected_change = Some((Some(parent.id()), previous_path.clone()));
                }
                let inherited = match previous_path.as_deref() {
                    Some(previous) => previous,
                    None => &current_path,
                };
                paths.entry(parent.id()).or_insert_with(BTreeSet::new).insert(inherited.to_owned());
                if !seen && changed && parent_entry.is_some() {
                    text_at(&repo, parent_tree, &relative, path)?;
                    seen = true;
                }
            }
            if let Some((parent, previous_path)) = selected_change {
                if history.len() == MAX_HISTORY_COMMITS {
                    return Err(refused(path, HISTORY_LIMIT));
                }
                history.push(FileHistoryEntry {
                    sha: oid.to_string(),
                    path: current_path,
                    previous_path,
                    parent_sha: parent.map(|value| value.to_string()),
                    summary: match commit.summary().map_err(|_| refused(path, INVALID_TEXT))? {
                        Some(summary) => summary.to_owned(),
                        None => String::new(),
                    },
                    author: commit
                        .author()
                        .name()
                        .map_err(|_| refused(path, INVALID_TEXT))?
                        .to_owned(),
                    timestamp: commit.author().when().seconds(),
                    offset_minutes: commit.author().when().offset_minutes(),
                });
                seen = true;
            }
        }
    }
    if seen {
        Ok(history)
    } else {
        Err(Error::RevisionFileNotFound { revision: selected_sha, path: path.to_owned() })
    }
}

pub fn file_blame(
    repo_path: &str,
    path: &str,
    revision: Option<&str>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<FileBlame, Error> {
    let relative = validated_diff_path(path)?;
    checkpoint()?;
    let repo = open_repository(repo_path)?;
    let commit = revision_commit(&repo, revision)?;
    let tree = commit.tree().map_err(|error| git_err(OPERATION, error))?;
    let bytes = text_at(&repo, &tree, &relative, path)?;
    let source = std::str::from_utf8(&bytes).map_err(|_| refused(path, INVALID_TEXT))?;
    if source.lines().count() > MAX_BLAME_LINES {
        return Err(refused(path, TOO_MANY_LINES));
    }
    let mut options = BlameOptions::new();
    options.newest_commit(commit.id());
    let blame = repo
        .blame_file(&relative, Some(&mut options))
        .map_err(|error| git_err(OPERATION, error))?;
    let cut = crate::purge_repack::shallow_boundaries(&repo)?;
    let mut lines = Vec::new();
    let mut parent_paths: HashMap<(Oid, String), Option<String>> = HashMap::new();
    for (index, content) in source.lines().enumerate() {
        checkpoint()?;
        let number = index + 1;
        let hunk = blame.get_line(number).ok_or_else(|| refused(path, LINE_MISSING))?;
        let sha: Oid = hunk.final_commit_id();
        let origin = repo.find_commit(sha).map_err(|error| git_err(OPERATION, error))?;
        let original_path = hunk
            .path()
            .map(|value| crate::path_identity::encode(value.as_os_str().as_encoded_bytes()))
            .ok_or_else(|| refused(path, MISSING_FILE))?;
        let parent_key = (sha, original_path.clone());
        let previous_path = match parent_paths.get(&parent_key) {
            Some(cached) => cached.clone(),
            None => {
                let computed = parent_path(&repo, &origin, &original_path)?;
                parent_paths.insert(parent_key, computed.clone());
                computed
            }
        };
        let before_history = cut.contains(&sha);
        let mut line = FileBlameLine {
            number,
            content: content.to_owned(),
            sha: sha.to_string(),
            original_path,
            original_line: hunk.orig_start_line() + number - hunk.final_start_line(),
            author: origin.author().name().map_err(|_| refused(path, INVALID_TEXT))?.to_owned(),
            author_email: origin
                .author()
                .email()
                .map_err(|_| refused(path, INVALID_TEXT))?
                .to_owned(),
            timestamp: origin.author().when().seconds(),
            offset_minutes: origin.author().when().offset_minutes(),
            summary: origin
                .summary()
                .map_err(|_| refused(path, INVALID_TEXT))?
                .ok_or_else(|| refused(path, INVALID_TEXT))?
                .to_owned(),
            parent_sha: if origin.parent_count() == 0 {
                None
            } else {
                Some(origin.parent_id(0).map_err(|error| git_err(OPERATION, error))?.to_string())
            },
            parent_path: previous_path,
            before_history,
        };
        if before_history {
            line.author.clear();
            line.author_email.clear();
        }
        lines.push(line);
    }
    Ok(FileBlame { revision: commit.id().to_string(), path: path.to_owned(), lines })
}
