use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use git2::{ApplyLocation, ApplyOptions, Commit, Delta, Diff, FileMode, Oid, Patch, Repository};
use shared_errors::Error;
use shared_types::HunkSelection;

use crate::{
    diff::{live_diff, selection_id},
    repository::{git_err, open_repository},
    validation::validated_repo_path,
};

const SELECTION_ID_BYTES: usize = 40;
const STALE_SELECTION: &str = "selection is stale, forged, or from another diff target";
const UNSUPPORTED_PARTIAL: &str =
    "partial operations require a modified regular text file with unchanged mode and path";
const SNAPSHOT_IO: &str = "selection_snapshot";
const INVALID_SNAPSHOT_PATH: &str = "index path is not a safe repository-relative path";
const INVALID_PAYLOAD: &str = "selection must contain exactly 40 lowercase hexadecimal bytes";

pub fn stage_file(repo_path: &str, path: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let target = validated_repo_path(&repo, path)?;
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;

    match std::fs::symlink_metadata(target) {
        Ok(_) => index.add_path(Path::new(path)).map_err(|err| staging_err("add_path", err))?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            index.remove_path(Path::new(path)).map_err(|err| staging_err("remove_path", err))?;
        }
        Err(err) => return Err(snapshot_io(err)),
    }

    index.write().map_err(|err| staging_err("index_write", err))
}

pub fn unstage_file(repo_path: &str, path: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    validated_repo_path(&repo, path)?;
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;
    let commit = head_commit(&repo)?;
    let mut original = git2::Index::new().map_err(|err| staging_err("index_new", err))?;
    if let Some(commit) = commit {
        let tree = commit.tree().map_err(|err| staging_err("head_tree", err))?;
        original.read_tree(&tree).map_err(|err| staging_err("index_read_tree", err))?;
    }
    match original.get_path(Path::new(path), 0) {
        Some(entry) => index.add(&entry).map_err(|err| staging_err("index_add", err))?,
        None => {
            index.remove_path(Path::new(path)).map_err(|err| staging_err("remove_path", err))?
        }
    }
    index.write().map_err(|err| staging_err("index_write", err))
}

pub fn stage_hunk(repo_path: &str, selection: &HunkSelection) -> Result<(), Error> {
    apply_selection(repo_path, selection, false, false, ApplyLocation::Index)
}

pub fn unstage_hunk(repo_path: &str, selection: &HunkSelection) -> Result<(), Error> {
    apply_selection(repo_path, selection, true, true, ApplyLocation::Index)
}

pub fn discard_hunk(repo_path: &str, selection: &HunkSelection) -> Result<(), Error> {
    apply_selection(repo_path, selection, false, true, ApplyLocation::WorkDir)
}

fn head_commit(repo: &Repository) -> Result<Option<Commit<'_>>, Error> {
    match repo.head() {
        Ok(reference) => {
            let commit =
                reference.peel_to_commit().map_err(|err| git_err("head_peel_to_commit", err))?;
            Ok(Some(commit))
        }
        Err(err)
            if err.code() == git2::ErrorCode::UnbornBranch
                || err.code() == git2::ErrorCode::NotFound =>
        {
            Ok(None)
        }
        Err(err) => Err(git_err("head", err)),
    }
}

pub(crate) fn selection_error() -> Error {
    Error::Staging { operation: "validate_selection", detail: STALE_SELECTION.to_string() }
}

fn unsupported_partial() -> Error {
    Error::Staging { operation: "unsupported_partial", detail: UNSUPPORTED_PARTIAL.to_string() }
}

fn apply_selection(
    repo_path: &str,
    selection: &HunkSelection,
    staged: bool,
    reverse: bool,
    location: ApplyLocation,
) -> Result<(), Error> {
    if selection.id.len() != SELECTION_ID_BYTES
        || !selection.id.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(Error::Validation { reason: INVALID_PAYLOAD.to_string() });
    }
    let repo = open_repository(repo_path)?;
    let before = snapshot(&repo)?;
    let diff = live_diff(&repo, staged, false, None)?;
    let (file_index, hunk_index) = find_selection(&before, &diff, selection, staged)?;
    let delta = diff.get_delta(file_index).ok_or_else(selection_error)?;
    if delta.status() != Delta::Modified
        || delta.old_file().path_bytes() != delta.new_file().path_bytes()
        || delta.old_file().mode() != delta.new_file().mode()
        || !matches!(delta.old_file().mode(), FileMode::Blob | FileMode::BlobExecutable)
        || delta.old_file().is_binary()
        || delta.new_file().is_binary()
    {
        return Err(unsupported_partial());
    }
    let path = delta.new_file().path().and_then(Path::to_str).ok_or_else(unsupported_partial)?;
    validated_repo_path(&repo, path)?;
    validate_partial_path(&repo, path)?;
    let patch = Patch::from_diff(&diff, file_index)
        .map_err(|err| staging_err("selection_patch", err))?
        .ok_or_else(unsupported_partial)?;
    let (hunk, _) = patch.hunk(hunk_index).map_err(|err| staging_err("selection_hunk", err))?;
    let selected_range = if reverse {
        (hunk.new_start(), hunk.new_lines(), hunk.old_start(), hunk.old_lines())
    } else {
        (hunk.old_start(), hunk.old_lines(), hunk.new_start(), hunk.new_lines())
    };
    // NGG-15 / NGG-52: native deltas own headers; partial renames are refused.
    let selected_diff = live_diff(&repo, staged, reverse, Some(path))?;
    if selected_diff.deltas().len() != 1 {
        return Err(unsupported_partial());
    }
    let selected_delta = selected_diff.get_delta(0).ok_or_else(unsupported_partial)?;
    if selected_delta.old_file().path_bytes() != delta.old_file().path_bytes()
        || selected_delta.new_file().path_bytes() != delta.new_file().path_bytes()
    {
        return Err(unsupported_partial());
    }
    let selected_patch = Patch::from_diff(&selected_diff, 0)
        .map_err(|err| staging_err("selected_patch", err))?
        .ok_or_else(unsupported_partial)?;
    let mut matching_hunks = 0;
    for index in 0..selected_patch.num_hunks() {
        let (hunk, _) =
            selected_patch.hunk(index).map_err(|err| staging_err("selected_hunk", err))?;
        if (hunk.old_start(), hunk.old_lines(), hunk.new_start(), hunk.new_lines())
            == selected_range
        {
            matching_hunks += 1;
        }
    }
    if matching_hunks != 1 {
        return Err(unsupported_partial());
    }
    let mut options = ApplyOptions::new();
    options.hunk_callback(|hunk| {
        hunk.is_some_and(|hunk| {
            (hunk.old_start(), hunk.old_lines(), hunk.new_start(), hunk.new_lines())
                == selected_range
        })
    });
    if before != snapshot(&repo)? {
        return Err(selection_error());
    }
    if matches!(location, ApplyLocation::WorkDir) {
        return discard_selected_diff(&repo, path, &selected_diff, &mut options, &before);
    }
    repo.apply(&selected_diff, location, Some(&mut options))
        .map_err(|err| staging_err("apply_selected_hunk", err))
}

fn discard_selected_diff(
    repo: &Repository,
    path: &str,
    diff: &Diff<'_>,
    options: &mut ApplyOptions<'_>,
    before: &Oid,
) -> Result<(), Error> {
    let target = validated_repo_path(repo, path)?;
    let content = std::fs::read(&target).map_err(snapshot_io)?;
    let index = repo.index().map_err(|err| staging_err("repo_index", err))?;
    let mut entry = index.get_path(Path::new(path), 0).ok_or_else(unsupported_partial)?;
    entry.id = repo.blob(&content).map_err(|err| staging_err("discard_preimage", err))?;
    let mut preimage = git2::Index::new().map_err(|err| staging_err("index_new", err))?;
    preimage.add(&entry).map_err(|err| staging_err("index_add", err))?;
    let tree_id =
        preimage.write_tree_to(repo).map_err(|err| staging_err("discard_preimage_tree", err))?;
    let tree = repo.find_tree(tree_id).map_err(|err| staging_err("find_tree", err))?;
    let postimage = repo
        .apply_to_tree(&tree, diff, Some(options))
        .map_err(|err| staging_err("apply_selected_hunk", err))?;
    let entry = postimage.get_path(Path::new(path), 0).ok_or_else(unsupported_partial)?;
    let blob = repo.find_blob(entry.id).map_err(|err| staging_err("discard_postimage", err))?;
    if *before != snapshot(repo)? {
        return Err(selection_error());
    }
    validate_partial_path(repo, path)?;
    std::fs::write(target, blob.content()).map_err(snapshot_io)
}

fn find_selection(
    snapshot: &Oid,
    diff: &Diff<'_>,
    selection: &HunkSelection,
    staged: bool,
) -> Result<(usize, usize), Error> {
    for file_index in 0..diff.deltas().len() {
        let patch = Patch::from_diff(diff, file_index)
            .map_err(|err| staging_err("selection_patch", err))?;
        if let Some(mut patch) = patch {
            let bytes = patch.to_buf().map_err(|err| staging_err("selection_patch_bytes", err))?;
            for hunk_index in 0..patch.num_hunks() {
                if selection_id(snapshot, &bytes, hunk_index, staged)? == selection.id {
                    return Ok((file_index, hunk_index));
                }
            }
        }
    }
    Err(selection_error())
}

pub(crate) fn snapshot(repo: &Repository) -> Result<Oid, Error> {
    let mut bytes = Vec::new();
    let root = repo.workdir().ok_or_else(unsupported_partial)?;
    append_digest(&mut bytes, root.as_os_str().as_encoded_bytes())?;
    let mut index = repo.index().map_err(|err| staging_err("snapshot_index", err))?;
    index.read(true).map_err(|err| staging_err("snapshot_index_read", err))?;
    let index_path = index.path().ok_or_else(unsupported_partial)?;
    match std::fs::read(index_path) {
        Ok(content) => {
            bytes.push(1);
            append_digest(&mut bytes, &content)?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => bytes.push(0),
        Err(err) => return Err(snapshot_io(err)),
    }
    let mut tracked = SnapshotPaths::default();
    tracked.add_index(&index)?;
    match head_commit(repo)? {
        Some(commit) => {
            bytes.push(1);
            bytes.extend_from_slice(commit.id().as_bytes());
            let tree = commit.tree().map_err(|err| staging_err("snapshot_head_tree", err))?;
            let mut head_index =
                git2::Index::new().map_err(|err| staging_err("snapshot_head_index", err))?;
            head_index.read_tree(&tree).map_err(|err| staging_err("snapshot_head_entries", err))?;
            tracked.add_index(&head_index)?;
        }
        None => bytes.push(0),
    }
    snapshot_directory(repo, root, root, Some(&tracked), false, &mut bytes)?;
    Oid::hash_object(git2::ObjectType::Blob, &bytes).map_err(|err| staging_err(SNAPSHOT_IO, err))
}

#[derive(Default)]
pub(crate) struct SnapshotPaths {
    pub(crate) children: BTreeMap<OsString, SnapshotPaths>,
}

impl SnapshotPaths {
    pub(crate) fn add_index(&mut self, index: &git2::Index) -> Result<(), Error> {
        for entry in index.iter() {
            let path = snapshot_index_path(&entry.path)?;
            let mut node = &mut *self;
            for component in path.components() {
                let Component::Normal(name) = component else {
                    return Err(invalid_snapshot_path());
                };
                if name.as_encoded_bytes().eq_ignore_ascii_case(b".git") {
                    return Err(invalid_snapshot_path());
                }
                node = node.children.entry(name.to_os_string()).or_default();
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn snapshot_index_path(bytes: &[u8]) -> Result<PathBuf, Error> {
    use std::os::unix::ffi::OsStrExt;
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(invalid_snapshot_path());
    }
    Ok(Path::new(std::ffi::OsStr::from_bytes(bytes)).to_path_buf())
}

#[cfg(not(unix))]
fn snapshot_index_path(bytes: &[u8]) -> Result<PathBuf, Error> {
    let value = std::str::from_utf8(bytes).map_err(|_| invalid_snapshot_path())?;
    if value.is_empty() || value.as_bytes().contains(&0) {
        return Err(invalid_snapshot_path());
    }
    Ok(PathBuf::from(value))
}

fn invalid_snapshot_path() -> Error {
    Error::Validation { reason: INVALID_SNAPSHOT_PATH.to_string() }
}

fn snapshot_directory(
    repo: &Repository,
    root: &Path,
    directory: &Path,
    tracked: Option<&SnapshotPaths>,
    ignored: bool,
    bytes: &mut Vec<u8>,
) -> Result<(), Error> {
    let nested_owns_paths = match tracked {
        Some(paths) => paths.children.is_empty(),
        None => true,
    };
    if directory != root && nested_owns_paths && snapshot_nested_repository(directory, bytes)? {
        return Ok(());
    }
    let mut names = std::collections::BTreeSet::new();
    if let Some(tracked) = tracked {
        names.extend(tracked.children.keys().cloned());
    }
    if !ignored {
        for entry in std::fs::read_dir(directory).map_err(snapshot_io)? {
            names.insert(entry.map_err(snapshot_io)?.file_name());
        }
    }
    for name in names {
        if name == ".git" {
            continue;
        }
        let path = directory.join(&name);
        let relative = path.strip_prefix(root).map_err(|_| invalid_snapshot_path())?;
        let tracked_child = tracked.and_then(|node| node.children.get(&name));
        let ignored_child = repo
            .status_should_ignore(relative)
            .map_err(|err| staging_err("snapshot_ignore", err))?;
        if ignored_child && tracked_child.is_none() {
            continue;
        }
        append_digest(bytes, path.as_os_str().as_encoded_bytes())?;
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && tracked_child.is_some() => {
                bytes.push(b'x');
                continue;
            }
            Err(err) => return Err(snapshot_io(err)),
        };
        append_permissions(bytes, &metadata);
        if metadata.is_symlink() {
            bytes.push(b'l');
            let target = std::fs::read_link(&path).map_err(snapshot_io)?;
            append_digest(bytes, target.as_os_str().as_encoded_bytes())?;
        } else if metadata.is_dir() {
            bytes.push(b'd');
            snapshot_directory(repo, root, &path, tracked_child, ignored_child, bytes)?;
        } else if metadata.is_file() {
            bytes.push(b'f');
            let oid = Oid::hash_file(git2::ObjectType::Blob, &path)
                .map_err(|err| staging_err(SNAPSHOT_IO, err))?;
            bytes.extend_from_slice(oid.as_bytes());
        } else {
            return Err(unsupported_partial());
        }
    }
    Ok(())
}

fn snapshot_nested_repository(directory: &Path, bytes: &mut Vec<u8>) -> Result<bool, Error> {
    let metadata = match std::fs::symlink_metadata(directory.join(".git")) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(snapshot_io(err)),
    };
    if metadata.is_symlink() {
        return Err(unsupported_partial());
    }
    let nested = Repository::open(directory)
        .map_err(|err| staging_err("snapshot_nested_repository", err))?;
    let nested_root = nested.workdir().ok_or_else(unsupported_partial)?;
    if nested_root.canonicalize().map_err(snapshot_io)?
        != directory.canonicalize().map_err(snapshot_io)?
    {
        return Err(unsupported_partial());
    }
    bytes.push(b'g');
    bytes.extend_from_slice(snapshot(&nested)?.as_bytes());
    Ok(true)
}

fn append_digest(bytes: &mut Vec<u8>, content: &[u8]) -> Result<(), Error> {
    let oid = Oid::hash_object(git2::ObjectType::Blob, content)
        .map_err(|err| staging_err(SNAPSHOT_IO, err))?;
    bytes.extend_from_slice(oid.as_bytes());
    Ok(())
}

fn snapshot_io(err: std::io::Error) -> Error {
    Error::Staging { operation: SNAPSHOT_IO, detail: err.to_string() }
}

fn staging_err(operation: &'static str, err: git2::Error) -> Error {
    Error::Staging { operation, detail: err.message().to_string() }
}

fn validate_partial_path(repo: &Repository, path: &str) -> Result<(), Error> {
    let mut target = repo.workdir().ok_or_else(unsupported_partial)?.to_path_buf();
    for component in Path::new(path).components() {
        let name = component.as_os_str().to_str().ok_or_else(unsupported_partial)?;
        if name.eq_ignore_ascii_case(".git") {
            return Err(unsupported_partial());
        }
        target.push(component);
        if std::fs::symlink_metadata(&target).map_err(snapshot_io)?.is_symlink() {
            return Err(unsupported_partial());
        }
    }
    if !std::fs::symlink_metadata(target).map_err(snapshot_io)?.is_file() {
        return Err(unsupported_partial());
    }
    Ok(())
}

#[cfg(unix)]
fn append_permissions(bytes: &mut Vec<u8>, metadata: &std::fs::Metadata) {
    use std::os::unix::fs::PermissionsExt;
    bytes.extend_from_slice(&metadata.permissions().mode().to_le_bytes());
}

#[cfg(not(unix))]
fn append_permissions(bytes: &mut Vec<u8>, metadata: &std::fs::Metadata) {
    bytes.push(u8::from(metadata.permissions().readonly()));
}
