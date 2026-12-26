use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use git2::{Delta, DiffFile, FileMode, Index, Oid, Repository, Tree};
use shared_errors::{Error, MarkedFile};

use crate::{
    conflicts::{MAX_CONFLICT_WORKDIR_BYTES, first_conflict_side_entry, incoming_revision},
    path_identity::encode,
    pathspecs::Pathspec,
    repository::{git_err, open_repository, with_admitted_worktree},
    validation::{validated_diff_path, validated_path},
};

const CHECK_MARKERS: &str = "check_conflict_markers";
const MARKER_KINDS: &[u8] = b"<>";
const MARKER_SIZE: usize = 7;
const MARKED_LINES_NAMED: usize = 6;

pub(crate) fn marker_lines(kinds: &[u8], mut reader: impl BufRead) -> std::io::Result<Vec<u32>> {
    let mut head = Vec::with_capacity(MARKER_SIZE + 1);
    let mut line = 1_u32;
    let mut found = Vec::new();
    loop {
        let chunk = reader.fill_buf()?;
        let read = chunk.len();
        for &byte in chunk.iter().chain((read == 0).then_some(&b'\n')) {
            if byte != b'\n' {
                if head.len() <= MARKER_SIZE {
                    head.push(byte);
                }
                continue;
            }
            if is_marker(kinds, &head) && found.len() < MARKED_LINES_NAMED {
                found.push(line);
            }
            head.clear();
            line = line.saturating_add(1);
        }
        if read == 0 {
            return Ok(found);
        }
        reader.consume(read);
    }
}

fn is_marker(kinds: &[u8], head: &[u8]) -> bool {
    head.get(..MARKER_SIZE)
        .is_some_and(|start| kinds.iter().any(|&kind| start.iter().all(|&byte| byte == kind)))
        && head.get(MARKER_SIZE).is_none_or(u8::is_ascii_whitespace)
}

pub fn refuse_marked_conflicts(
    repo_path: &str,
    pathspecs: &[String],
    literal: bool,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let index = read_index(&repo)?;
    if !index.has_conflicts() {
        return Ok(());
    }
    let specs = pathspecs
        .iter()
        .map(|raw| {
            if literal {
                Ok(Pathspec::literal(raw, &validated_path(raw)?))
            } else {
                Pathspec::parse(raw)
            }
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut conflicted = BTreeSet::new();
    for conflict in index.conflicts().map_err(|err| git_err(CHECK_MARKERS, err))? {
        let conflict = conflict.map_err(|err| git_err(CHECK_MARKERS, err))?;
        conflicted.extend(first_conflict_side_entry(&conflict).map(|entry| entry.path.clone()));
    }
    let mut marked = Vec::new();
    for raw in conflicted {
        let mut selected = false;
        for spec in &specs {
            selected |= spec.matches(&repo, &raw)?;
        }
        if selected {
            let path = encode(&raw);
            let lines = worktree_marker_lines(&repo, &path)?;
            if !lines.is_empty() {
                marked.push(MarkedFile { path, lines });
            }
        }
    }
    refuse(marked)
}

pub fn refuse_staged_markers(repo_path: &str, continuing: bool) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let index = read_index(&repo)?;
    refuse(staged_markers(&repo, &index, continuing)?)
}

pub(crate) fn refuse_tree_markers(repo: &Repository, tree: Oid) -> Result<(), Error> {
    let git = |err: git2::Error| git_err(CHECK_MARKERS, err);
    let mut index = Index::new_ext(repo.object_format()).map_err(git)?;
    index.read_tree(&repo.find_tree(tree).map_err(git)?).map_err(git)?;
    refuse(staged_markers(repo, &index, false)?)
}

pub fn refuse_sequencer_markers(
    source_worktree_path: &str,
    sequencer_path: &str,
) -> Result<(), Error> {
    with_admitted_worktree(Path::new(source_worktree_path), CHECK_MARKERS, || {
        refuse_staged_markers(sequencer_path, true)
    })
}

fn refuse(files: Vec<MarkedFile>) -> Result<(), Error> {
    if files.is_empty() { Ok(()) } else { Err(Error::ConflictMarkers { files }) }
}

fn read_index(repo: &Repository) -> Result<Index, Error> {
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;
    index.read(false).map_err(|err| git_err("index_read", err))?;
    Ok(index)
}

fn worktree_marker_lines(repo: &Repository, path: &str) -> Result<Vec<u32>, Error> {
    let Some(workdir) = repo.workdir() else {
        return Ok(Vec::new());
    };
    let target = workdir.join(validated_diff_path(path)?);
    let failed =
        |err: std::io::Error| Error::Conflict { path: path.into(), detail: err.to_string() };
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(Vec::new()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(failed(err)),
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&target)
        .map_err(failed)?;
    marker_lines(MARKER_KINDS, BufReader::new(file)).map_err(failed)
}

fn blob_marker_lines(
    repo: &Repository,
    path: &Path,
    oid: Oid,
    read_all: bool,
) -> Result<Vec<u32>, Error> {
    let git = |err: git2::Error| git_err(CHECK_MARKERS, err);
    let (size, _) = repo.odb().map_err(git)?.read_header(oid).map_err(git)?;
    if !read_all && size as u64 > MAX_CONFLICT_WORKDIR_BYTES {
        return Ok(Vec::new());
    }
    let blob = repo.find_blob(oid).map_err(git)?;
    if !read_all && blob.is_binary() {
        return Ok(Vec::new());
    }
    marker_lines(MARKER_KINDS, blob.content())
        .map_err(|err| Error::Conflict { path: path.into(), detail: err.to_string() })
}

fn diff_marker_lines(
    repo: &Repository,
    file: DiffFile<'_>,
    read_all: bool,
) -> Result<Vec<u32>, Error> {
    let Some(path) = file.path() else {
        return Ok(Vec::new());
    };
    if file.id().is_zero() || !matches!(file.mode(), FileMode::Blob | FileMode::BlobExecutable) {
        return Ok(Vec::new());
    }
    blob_marker_lines(repo, path, file.id(), read_all)
}

fn incoming_tree(repo: &Repository) -> Result<Option<Tree<'_>>, Error> {
    let Some(revision) = incoming_revision(repo.state()) else {
        return Ok(None);
    };
    match repo.revparse_single(revision) {
        Ok(object) => object.peel_to_tree().map(Some).map_err(|err| git_err(CHECK_MARKERS, err)),
        Err(err) if err.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(err) => Err(git_err(CHECK_MARKERS, err)),
    }
}

fn staged_markers(
    repo: &Repository,
    index: &Index,
    read_all: bool,
) -> Result<Vec<MarkedFile>, Error> {
    let head = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(|err| git_err(CHECK_MARKERS, err))?),
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => None,
        Err(err) => return Err(git_err(CHECK_MARKERS, err)),
    };
    let incoming = incoming_tree(repo)?;
    let diff = repo
        .diff_tree_to_index(head.as_ref(), Some(index), None)
        .map_err(|err| git_err(CHECK_MARKERS, err))?;
    let mut marked = Vec::new();
    for delta in diff.deltas() {
        if !matches!(delta.status(), Delta::Added | Delta::Modified | Delta::Typechange) {
            continue;
        }
        let Some(path) = delta.new_file().path() else {
            continue;
        };
        let theirs = match incoming.as_ref().map(|tree| tree.get_path(path)) {
            Some(Ok(entry)) => Some(entry.id()),
            Some(Err(err)) if err.code() != git2::ErrorCode::NotFound => {
                return Err(git_err(CHECK_MARKERS, err));
            }
            Some(Err(_)) | None => None,
        };
        if theirs == Some(delta.new_file().id()) {
            continue;
        }
        crate::external_filter::cancellation()?;
        let lines = diff_marker_lines(repo, delta.new_file(), read_all)?;
        if lines.is_empty() || !diff_marker_lines(repo, delta.old_file(), read_all)?.is_empty() {
            continue;
        }
        if let Some(oid) = theirs
            && !blob_marker_lines(repo, path, oid, read_all)?.is_empty()
        {
            continue;
        }
        let path = encode(path.as_os_str().as_bytes());
        marked.push(MarkedFile { path, lines });
    }
    Ok(marked)
}
