use std::fs::OpenOptions;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use git2::{AttrCheckFlags, Delta, DiffFile, FileMode, Index, Repository, Tree};
use shared_errors::{Error, MarkedFile};

use crate::{
    conflicts::{conflict_paths, incoming_revision},
    pathspecs::Pathspec,
    repository::{git_err, open_repository},
    validation::validated_path,
};

const CHECK_MARKERS: &str = "check_conflict_markers";
const MARKER_KINDS: &[u8] = b"<>=";
const MARKER_SIZE: usize = 7;
const MAX_MARKER_SIZE: usize = 64;
const MARKER_SIZE_ATTRIBUTE: &str = "conflict-marker-size";
const MARKED_LINES_NAMED: usize = 6;

pub(crate) struct MarkerScan {
    kinds: &'static [u8],
    sizes: Vec<usize>,
    head: Vec<u8>,
    line: u32,
    found: Vec<u32>,
}

impl MarkerScan {
    pub(crate) fn new(kinds: &'static [u8], declared: Option<usize>) -> Self {
        let declared = declared.filter(|size| (1..=MAX_MARKER_SIZE).contains(size));
        let sizes = std::iter::once(MARKER_SIZE).chain(declared).collect();
        Self { kinds, sizes, head: Vec::new(), line: 1, found: Vec::new() }
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == b'\n' {
                self.close_line();
                self.head.clear();
                self.line = self.line.saturating_add(1);
            } else if self.head.len() <= MAX_MARKER_SIZE {
                self.head.push(byte);
            }
        }
    }

    pub(crate) fn finish(mut self) -> Vec<u32> {
        self.close_line();
        self.found
    }

    fn close_line(&mut self) {
        let marker = self.sizes.iter().any(|&size| {
            self.kinds.iter().any(|&kind| {
                self.head.len() >= size
                    && self.head.iter().take(size).all(|&byte| byte == kind)
                    && self.head.get(size).is_none_or(u8::is_ascii_whitespace)
            })
        });
        if marker && self.found.len() < MARKED_LINES_NAMED {
            self.found.push(self.line);
        }
    }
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
    let mut marked = Vec::new();
    for path in conflict_paths(CHECK_MARKERS, &index)? {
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

pub fn refuse_staged_markers(repo_path: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let index = read_index(&repo)?;
    refuse(staged_markers(&repo, &index)?)
}

fn refuse(files: Vec<MarkedFile>) -> Result<(), Error> {
    if files.is_empty() { Ok(()) } else { Err(Error::ConflictMarkers { files }) }
}

fn read_index(repo: &Repository) -> Result<Index, Error> {
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;
    index.read(false).map_err(|err| git_err("index_read", err))?;
    Ok(index)
}

fn marker_scan(repo: &Repository, path: &Path) -> Result<MarkerScan, Error> {
    let declared = repo
        .get_attr(path, MARKER_SIZE_ATTRIBUTE, AttrCheckFlags::default())
        .map_err(|err| git_err(CHECK_MARKERS, err))?
        .and_then(|value| value.parse().ok());
    Ok(MarkerScan::new(MARKER_KINDS, declared))
}

fn worktree_marker_lines(repo: &Repository, path: &str) -> Result<Vec<u32>, Error> {
    let Some(workdir) = repo.workdir() else {
        return Ok(Vec::new());
    };
    let relative = validated_path(path)?;
    let target = workdir.join(&relative);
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
    let mut reader = BufReader::new(file);
    let mut scan = marker_scan(repo, &relative)?;
    loop {
        let chunk = reader.fill_buf().map_err(failed)?;
        if chunk.is_empty() {
            return Ok(scan.finish());
        }
        scan.feed(chunk);
        let read = chunk.len();
        reader.consume(read);
    }
}

fn blob_marker_lines(repo: &Repository, file: DiffFile<'_>) -> Result<Vec<u32>, Error> {
    let Some(path) = file.path() else {
        return Ok(Vec::new());
    };
    if file.id().is_zero() || !matches!(file.mode(), FileMode::Blob | FileMode::BlobExecutable) {
        return Ok(Vec::new());
    }
    let blob = repo.find_blob(file.id()).map_err(|err| git_err(CHECK_MARKERS, err))?;
    let mut scan = marker_scan(repo, path)?;
    scan.feed(blob.content());
    Ok(scan.finish())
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

fn staged_markers(repo: &Repository, index: &Index) -> Result<Vec<MarkedFile>, Error> {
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
        let lines = blob_marker_lines(repo, delta.new_file())?;
        if lines.is_empty() || !blob_marker_lines(repo, delta.old_file())?.is_empty() {
            continue;
        }
        if let Some(oid) = theirs {
            let blob = repo.find_blob(oid).map_err(|err| git_err(CHECK_MARKERS, err))?;
            let mut scan = marker_scan(repo, path)?;
            scan.feed(blob.content());
            if !scan.finish().is_empty() {
                continue;
            }
        }
        let path = crate::path_identity::encode(path.as_os_str().as_encoded_bytes());
        marked.push(MarkedFile { path, lines });
    }
    Ok(marked)
}
