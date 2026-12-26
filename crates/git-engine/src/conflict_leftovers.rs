use std::fs::OpenOptions;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::OpenOptionsExt;

use git2::{Delta, DiffFile, FileMode, Index, Repository};
use shared_errors::{Error, MarkedFile};

use crate::{
    conflicts::conflict_paths,
    pathspecs::Pathspec,
    repository::{git_err, open_repository},
    validation::validated_path,
};

const CHECK_STAGING: &str = "check_conflict_markers";
const CHECK_CONTINUE: &str = "check_conflict_leftovers";
const UNMERGED_AT_CONTINUE: &str = "still unmerged, resolve and stage before continuing";
const START_MARKER: &[u8] = b"<<<<<<<";
const END_MARKER: &[u8] = b">>>>>>>";
const LINE_HEAD_BYTES: usize = 8;
const MARKED_LINES_NAMED: usize = 6;
const MAX_STAGED_SCAN_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub enum StagedSelection<'a> {
    File(&'a str),
    Pathspecs(&'a [String]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictMarkers {
    Refuse,
    Keep,
}

pub fn refuse_marked_conflicts(
    repo_path: &str,
    selection: StagedSelection<'_>,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let index = read_index(&repo)?;
    if !index.has_conflicts() {
        return Ok(());
    }
    let specs = match selection {
        StagedSelection::File(path) => vec![Pathspec::literal(path, &validated_path(path)?)],
        StagedSelection::Pathspecs(raw) => {
            raw.iter().map(|raw| Pathspec::parse(raw)).collect::<Result<Vec<_>, _>>()?
        }
    };
    let mut marked = Vec::new();
    for path in conflict_paths(CHECK_STAGING, &index)? {
        let mut selected = false;
        for spec in &specs {
            selected |= spec.matches(&repo, path.as_bytes())?;
        }
        if selected {
            let lines = worktree_marker_lines(&repo, &path)?;
            if !lines.is_empty() {
                marked.push(MarkedFile { path, lines });
            }
        }
    }
    refuse(marked)
}

pub fn refuse_conflict_leftovers(repo_path: &str, markers: ConflictMarkers) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let index = read_index(&repo)?;
    let unmerged = conflict_paths(CHECK_CONTINUE, &index)?;
    if let Some(first) = unmerged.first() {
        return Err(Error::Conflict {
            path: first.into(),
            detail: format!("{UNMERGED_AT_CONTINUE}: {}", unmerged.join(", ")),
        });
    }
    match markers {
        ConflictMarkers::Keep => Ok(()),
        ConflictMarkers::Refuse => refuse(staged_markers(&repo, &index)?),
    }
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
    let target = workdir.join(validated_path(path)?);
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
    marker_lines(BufReader::new(file)).map_err(failed)
}

fn marker_lines(mut reader: impl BufRead) -> std::io::Result<Vec<u32>> {
    let mut found = Vec::new();
    let mut head = Vec::with_capacity(LINE_HEAD_BYTES);
    let mut line = 1u32;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        for &byte in chunk {
            if byte == b'\n' {
                if is_marker(&head) && found.len() < MARKED_LINES_NAMED {
                    found.push(line);
                }
                head.clear();
                line = line.saturating_add(1);
            } else if head.len() < LINE_HEAD_BYTES {
                head.push(byte);
            }
        }
        let read = chunk.len();
        reader.consume(read);
    }
    if is_marker(&head) && found.len() < MARKED_LINES_NAMED {
        found.push(line);
    }
    Ok(found)
}

fn is_marker(head: &[u8]) -> bool {
    [START_MARKER, END_MARKER].iter().any(|marker| {
        head.strip_prefix(*marker)
            .is_some_and(|rest| rest.first().is_none_or(u8::is_ascii_whitespace))
    })
}

fn blob_marker_lines(repo: &Repository, file: DiffFile<'_>) -> Result<Vec<u32>, Error> {
    let oid = file.id();
    if oid.is_zero() || !matches!(file.mode(), FileMode::Blob | FileMode::BlobExecutable) {
        return Ok(Vec::new());
    }
    let database = repo.odb().map_err(|err| git_err("leftover_odb", err))?;
    let (size, kind) = database.read_header(oid).map_err(|err| git_err("leftover_header", err))?;
    if kind != git2::ObjectType::Blob || size > MAX_STAGED_SCAN_BYTES {
        return Ok(Vec::new());
    }
    let blob = repo.find_blob(oid).map_err(|err| git_err("leftover_blob", err))?;
    marker_lines(blob.content())
        .map_err(|err| Error::Git { operation: CHECK_CONTINUE, detail: err.to_string() })
}

fn staged_markers(repo: &Repository, index: &Index) -> Result<Vec<MarkedFile>, Error> {
    let head = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(|err| git_err("leftover_head", err))?),
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => None,
        Err(err) => return Err(git_err("leftover_head", err)),
    };
    let diff = repo
        .diff_tree_to_index(head.as_ref(), Some(index), None)
        .map_err(|err| git_err("leftover_diff", err))?;
    let mut marked = Vec::new();
    for delta in diff.deltas() {
        if !matches!(delta.status(), Delta::Added | Delta::Modified | Delta::Typechange) {
            continue;
        }
        let lines = blob_marker_lines(repo, delta.new_file())?;
        if lines.is_empty() || !blob_marker_lines(repo, delta.old_file())?.is_empty() {
            continue;
        }
        if let Some(path) = delta.new_file().path().and_then(std::path::Path::to_str) {
            marked.push(MarkedFile { path: path.to_owned(), lines });
        }
    }
    Ok(marked)
}
