use std::path::{Component, Path, PathBuf};

use git2::{Diff, ObjectType, Oid, Repository, Tree};
use shared_errors::Error;
use shared_types::{
    DiffContext, DiffContextRequest, DiffEncoding, DiffFile, DiffFileStatus, DiffLine,
    DiffLineOrigin, DiffTarget,
};

use crate::{
    diff::{head_tree, resolve_tree},
    mode_evidence::is_blob_mode,
    repository::{git_err, open_repository},
};

const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONTEXT_LINES: u32 = 200;
const MAX_PATH_BYTES: usize = 4096;
const JSON_ARRAY_DELIMITERS: usize = 2;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const BINARY_REASON: &str = "Unchanged context is unavailable for binary files.";
const SIZE_REASON: &str = "Unchanged context is limited to files of at most 4 MiB per side.";
const TYPE_REASON: &str = "Unchanged context requires regular files without symlink ancestors.";
const ENTRY_REASON: &str = "Unchanged context is unavailable for this diff entry.";
const STALE_REASON: &str = "Diff source changed. Reload the comparison before expanding context.";
const RANGE_REASON: &str = "Context range must contain 1–200 existing, aligned unchanged lines.";
const RESPONSE_REASON: &str = "Requested context exceeds the 256 KiB response limit.";
const PATH_REASON: &str =
    "Context path must be an exact repository-relative path outside Git metadata.";
const MISSING_REASON: &str = "Diff source is no longer available. Reload the comparison.";
const TREE_PATH_OPERATION: &str = "context_tree_path";

struct Sources {
    old: Vec<u8>,
    new: Vec<u8>,
}
enum Source {
    Bytes(Vec<u8>),
    Unavailable(&'static str),
}
enum SourcePair {
    Available(Sources),
    Unavailable(&'static str),
}

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
const UTF16_LE_BOM: &[u8] = &[0xFF, 0xFE];
const UTF16_BE_BOM: &[u8] = &[0xFE, 0xFF];

fn detect_encoding(bytes: &[u8]) -> DiffEncoding {
    if bytes.starts_with(UTF8_BOM) {
        DiffEncoding::Utf8Bom
    } else if bytes.starts_with(UTF16_LE_BOM) {
        DiffEncoding::Utf16Le
    } else if bytes.starts_with(UTF16_BE_BOM) {
        DiffEncoding::Utf16Be
    } else if std::str::from_utf8(bytes).is_ok() {
        DiffEncoding::Utf8
    } else {
        DiffEncoding::Unknown
    }
}

fn context_error(detail: &str) -> Error {
    Error::Diff { detail: detail.to_string() }
}
fn io_error(error: std::io::Error) -> Error {
    context_error(&format!("Context source read failed: {error}"))
}

pub(crate) fn attach_context(
    repo: &Repository,
    diff: &Diff<'_>,
    files: &mut [DiffFile],
    target: &DiffTarget,
) -> Result<(), Error> {
    for (position, file) in files.iter_mut().enumerate() {
        if file.binary {
            attach_context_for_file(repo, file, target, None, None)?;
            continue;
        }
        let Some(delta) = diff.get_delta(position) else {
            file.context_unavailable_reason = Some(ENTRY_REASON.to_string());
            continue;
        };
        let old_path_bytes = if file.status == DiffFileStatus::Added {
            None
        } else {
            delta.old_file().path_bytes().map(<[u8]>::to_vec)
        };
        let new_path_bytes = if file.status == DiffFileStatus::Deleted {
            None
        } else {
            delta.new_file().path_bytes().map(<[u8]>::to_vec)
        };
        attach_context_for_file(repo, file, target, old_path_bytes, new_path_bytes)?;
    }
    Ok(())
}

pub(crate) fn attach_context_for_file(
    repo: &Repository,
    file: &mut DiffFile,
    target: &DiffTarget,
    old_path_bytes: Option<Vec<u8>>,
    new_path_bytes: Option<Vec<u8>>,
) -> Result<(), Error> {
    if file.binary {
        file.context_unavailable_reason = Some(BINARY_REASON.to_string());
        return Ok(());
    }
    let mut context = DiffContext {
        id: String::new(),
        target: target.clone(),
        old_path_bytes,
        new_path_bytes,
        old_line_count: 0,
        new_line_count: 0,
    };
    match sources(repo, &context)? {
        SourcePair::Available(bytes) => {
            context.old_line_count = line_count(&bytes.old)?;
            context.new_line_count = line_count(&bytes.new)?;
            context.id = identity(repo, &context, &bytes)?;
            file.encoding = Some(detect_encoding(if file.status == DiffFileStatus::Deleted {
                &bytes.old
            } else {
                &bytes.new
            }));
            file.context = Some(context);
        }
        SourcePair::Unavailable(reason) => {
            file.context_unavailable_reason = Some(reason.to_string())
        }
    }
    Ok(())
}

pub fn get_diff_context(
    repo_path: &str,
    request: &DiffContextRequest,
) -> Result<Vec<DiffLine>, Error> {
    if request.count == 0
        || request.count > MAX_CONTEXT_LINES
        || request.old_start == 0
        || request.new_start == 0
    {
        return Err(context_error(RANGE_REASON));
    }
    if request.context.id.len() != crate::validation::SHA1_OID_HEX_LEN
        || !request
            .context
            .id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(context_error(STALE_REASON));
    }
    for path in
        [&request.context.old_path_bytes, &request.context.new_path_bytes].into_iter().flatten()
    {
        context_path(path)?;
    }
    let revisions: &[&str] = match &request.context.target {
        DiffTarget::TreeToTree { old_sha, new_sha } => &[old_sha, new_sha],
        DiffTarget::EmptyTreeToTree { new_sha } => &[new_sha],
        DiffTarget::TreeToWorkdir { sha } => &[sha],
        DiffTarget::TreeToIndex { old_sha } => &[old_sha],
        DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead => &[],
    };
    for sha in revisions {
        if !crate::validation::is_full_oid_hex(sha) {
            return Err(context_error(STALE_REASON));
        }
    }
    let repo = open_repository(repo_path)?;
    let bytes = match sources(&repo, &request.context)? {
        SourcePair::Available(bytes) => bytes,
        SourcePair::Unavailable(reason) => return Err(context_error(reason)),
    };
    if identity(&repo, &request.context, &bytes)? != request.context.id
        || line_count(&bytes.old)? != request.context.old_line_count
        || line_count(&bytes.new)? != request.context.new_line_count
    {
        return Err(context_error(STALE_REASON));
    }
    let old_end = request
        .old_start
        .checked_add(request.count - 1)
        .ok_or_else(|| context_error(RANGE_REASON))?;
    let new_end = request
        .new_start
        .checked_add(request.count - 1)
        .ok_or_else(|| context_error(RANGE_REASON))?;
    if old_end > request.context.old_line_count || new_end > request.context.new_line_count {
        return Err(context_error(RANGE_REASON));
    }
    let old = lines(&bytes.old).skip((request.old_start - 1) as usize).take(request.count as usize);
    let new = lines(&bytes.new).skip((request.new_start - 1) as usize).take(request.count as usize);
    let mut result = Vec::with_capacity(request.count as usize);
    let mut response_bytes = JSON_ARRAY_DELIMITERS;
    for (offset, (old_line, new_line)) in old.zip(new).enumerate() {
        if old_line != new_line {
            return Err(context_error(RANGE_REASON));
        }
        if old_line.len() > MAX_RESPONSE_BYTES {
            return Err(context_error(RESPONSE_REASON));
        }
        let line = DiffLine {
            origin: DiffLineOrigin::Context,
            old_lineno: Some(request.old_start + offset as u32),
            new_lineno: Some(request.new_start + offset as u32),
            content: String::from_utf8_lossy(old_line).into_owned(),
            raw_content: old_line.to_vec(),
        };
        let encoded = serde_json::to_vec(&line).map_err(|error| {
            context_error(&format!("Context line could not be encoded: {error}"))
        })?;
        response_bytes += encoded.len() + usize::from(!result.is_empty());
        if response_bytes > MAX_RESPONSE_BYTES {
            return Err(context_error(RESPONSE_REASON));
        }
        result.push(line);
    }
    if result.len() != request.count as usize {
        return Err(context_error(RANGE_REASON));
    }
    Ok(result)
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|byte| *byte == b'\n')
}
fn line_count(bytes: &[u8]) -> Result<u32, Error> {
    u32::try_from(lines(bytes).count()).map_err(|_| context_error(SIZE_REASON))
}

fn identity(repo: &Repository, context: &DiffContext, sources: &Sources) -> Result<String, Error> {
    let old_oid = Oid::hash_object(ObjectType::Blob, &sources.old)
        .map_err(|error| git_err("context_old_hash", error))?;
    let new_oid = Oid::hash_object(ObjectType::Blob, &sources.new)
        .map_err(|error| git_err("context_new_hash", error))?;
    let root = repo.path().canonicalize().map_err(io_error)?;
    let payload = serde_json::to_vec(&(
        root.as_os_str().as_encoded_bytes(),
        &context.target,
        &context.old_path_bytes,
        &context.new_path_bytes,
        context.old_line_count,
        context.new_line_count,
        old_oid.to_string(),
        new_oid.to_string(),
    ))
    .map_err(|error| context_error(&format!("Context identity could not be encoded: {error}")))?;
    Oid::hash_object(ObjectType::Blob, &payload)
        .map(|oid| oid.to_string())
        .map_err(|error| git_err("context_identity", error))
}

fn sources(repo: &Repository, context: &DiffContext) -> Result<SourcePair, Error> {
    let old = source(repo, &context.target, context.old_path_bytes.as_deref(), true)?;
    let new = source(repo, &context.target, context.new_path_bytes.as_deref(), false)?;
    match (old, new) {
        (Source::Bytes(old), Source::Bytes(new)) => Ok(SourcePair::Available(Sources { old, new })),
        (Source::Unavailable(reason), _) | (_, Source::Unavailable(reason)) => {
            Ok(SourcePair::Unavailable(reason))
        }
    }
}

fn source(
    repo: &Repository,
    target: &DiffTarget,
    bytes: Option<&[u8]>,
    old: bool,
) -> Result<Source, Error> {
    let Some(bytes) = bytes else {
        return Ok(Source::Bytes(Vec::new()));
    };
    let Some(path) = checked_path(bytes) else {
        return Ok(Source::Unavailable(ENTRY_REASON));
    };
    match (target, old) {
        (DiffTarget::WorkdirToIndex, false) => read_workdir(repo, &path),
        (DiffTarget::WorkdirToIndex, true)
        | (DiffTarget::IndexToHead, false)
        | (DiffTarget::TreeToIndex { .. }, false) => {
            let mut index = repo.index().map_err(|error| git_err("context_index", error))?;
            if !crate::own_head::is_borrowed(repo) {
                index.read(true).map_err(|error| git_err("context_index_read", error))?;
            }
            let Some(entry) = index.get_path(&path, 0) else {
                return Ok(Source::Unavailable(MISSING_REASON));
            };
            read_blob(repo, entry.id, entry.mode as i32)
        }
        (DiffTarget::IndexToHead, true) => {
            let Some(tree) = head_tree(repo)? else {
                return Ok(Source::Unavailable(MISSING_REASON));
            };
            tree_source(repo, &tree, &path, "context_head_path")
        }
        (DiffTarget::TreeToTree { old_sha, new_sha }, _) => {
            let tree = resolve_tree(repo, if old { old_sha } else { new_sha })?;
            tree_source(repo, &tree, &path, TREE_PATH_OPERATION)
        }
        (DiffTarget::EmptyTreeToTree { .. }, true) => Ok(Source::Bytes(Vec::new())),
        (DiffTarget::EmptyTreeToTree { new_sha }, false) => {
            let tree = resolve_tree(repo, new_sha)?;
            tree_source(repo, &tree, &path, TREE_PATH_OPERATION)
        }
        (DiffTarget::TreeToWorkdir { sha }, true) => {
            let tree = resolve_tree(repo, sha)?;
            tree_source(repo, &tree, &path, TREE_PATH_OPERATION)
        }
        (DiffTarget::TreeToWorkdir { .. }, false) => read_workdir(repo, &path),
        (DiffTarget::TreeToIndex { old_sha }, true) => {
            let tree = resolve_tree(repo, old_sha)?;
            tree_source(repo, &tree, &path, TREE_PATH_OPERATION)
        }
    }
}

fn tree_source(
    repo: &Repository,
    tree: &Tree<'_>,
    path: &Path,
    operation: &'static str,
) -> Result<Source, Error> {
    match tree_path_entry(repo, tree, path, operation)? {
        Some((oid, mode)) => read_blob(repo, oid, mode),
        None => Ok(Source::Unavailable(MISSING_REASON)),
    }
}

fn tree_path_entry(
    repo: &Repository,
    tree: &Tree<'_>,
    path: &Path,
    operation: &'static str,
) -> Result<Option<(Oid, i32)>, Error> {
    let mut current = tree.clone();
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(context_error(PATH_REASON));
        };
        let Some(entry) = current.get_name_bytes(name.as_encoded_bytes()) else {
            return Ok(None);
        };
        if components.peek().is_none() {
            return Ok(Some((entry.id(), entry.filemode())));
        }
        if entry.kind() != Some(ObjectType::Tree) {
            return Ok(None);
        }
        let entry_id = entry.id();
        drop(entry);
        current = repo.find_tree(entry_id).map_err(|error| git_err(operation, error))?;
    }
    Ok(None)
}

fn read_blob(repo: &Repository, oid: Oid, mode: i32) -> Result<Source, Error> {
    if !is_blob_mode(mode) {
        return Ok(Source::Unavailable(TYPE_REASON));
    }
    let odb = repo.odb().map_err(|error| git_err("context_odb", error))?;
    let (size, kind) =
        odb.read_header(oid).map_err(|error| git_err("context_blob_header", error))?;
    if size > MAX_SOURCE_BYTES {
        return Ok(Source::Unavailable(SIZE_REASON));
    }
    if kind != ObjectType::Blob {
        return Ok(Source::Unavailable(TYPE_REASON));
    }
    let blob = repo.find_blob(oid).map_err(|error| git_err("context_blob", error))?;
    if blob.is_binary() {
        return Ok(Source::Unavailable(BINARY_REASON));
    }
    Ok(Source::Bytes(blob.content().to_vec()))
}

fn context_path(bytes: &[u8]) -> Result<PathBuf, Error> {
    checked_path(bytes).ok_or_else(|| context_error(PATH_REASON))
}

fn checked_path(bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() || bytes.len() > MAX_PATH_BYTES || bytes.contains(&0) {
        return None;
    }
    if bytes
        .split(|byte| *byte == b'/')
        .any(|part| part.is_empty() || part == b"." || part == b"..")
    {
        return None;
    }
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    };
    #[cfg(not(unix))]
    let path = PathBuf::from(std::str::from_utf8(bytes).ok()?);
    for component in path.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        if name.as_encoded_bytes().eq_ignore_ascii_case(b".git") {
            return None;
        }
    }
    Some(path)
}

#[cfg(unix)]
fn read_workdir(repo: &Repository, path: &Path) -> Result<Source, Error> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::io::Read;
    let root = repo
        .workdir()
        .ok_or_else(|| context_error(MISSING_REASON))?
        .canonicalize()
        .map_err(io_error)?;
    let mut directory = open(
        &root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| io_error(error.into()))?;
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        if components.peek().is_some() {
            flags |= OFlags::DIRECTORY;
        }
        let descriptor = match openat(&directory, component.as_os_str(), flags, Mode::empty()) {
            Ok(descriptor) => descriptor,
            Err(error)
                if error == rustix::io::Errno::LOOP || error == rustix::io::Errno::NOTDIR =>
            {
                return Ok(Source::Unavailable(TYPE_REASON));
            }
            Err(error) => return Err(io_error(error.into())),
        };
        if components.peek().is_some() {
            directory = descriptor;
            continue;
        }
        let file = std::fs::File::from(descriptor);
        let metadata = file.metadata().map_err(io_error)?;
        if !metadata.is_file() {
            return Ok(Source::Unavailable(TYPE_REASON));
        }
        if metadata.len() > MAX_SOURCE_BYTES as u64 {
            return Ok(Source::Unavailable(SIZE_REASON));
        }
        let mut bytes = Vec::new();
        file.take(MAX_SOURCE_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(io_error)?;
        if bytes.len() > MAX_SOURCE_BYTES {
            return Ok(Source::Unavailable(SIZE_REASON));
        }
        if bytes.contains(&0) {
            return Ok(Source::Unavailable(BINARY_REASON));
        }
        return Ok(Source::Bytes(bytes));
    }
    Err(context_error(PATH_REASON))
}

#[cfg(not(unix))]
fn read_workdir(_repo: &Repository, _path: &Path) -> Result<Source, Error> {
    Ok(Source::Unavailable("Safe worktree context reads are unavailable on this platform."))
}
