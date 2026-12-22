use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use git2::{Branch, ErrorCode, ObjectFormat, Oid, Repository, RepositoryState};
use shared_errors::Error;

use crate::git_directory_case::{
    CaseSensitivity, path_is_within_directory as path_matches_directory,
};
use crate::repository::git_err;
use crate::status::OpenSequence;

const REF_NAME_PREFIX: &str = "refs/";
const HEAD_REF: &str = "HEAD";
const READ_SEQUENCE_OPERATION: &str = "read_sequence";
const SEQUENCE_TODO_PATH: &str = "sequencer/todo";
const SEQUENCE_PICK: &str = "pick";
const SEQUENCE_REVERT: &str = "revert";
const SEQUENCE_LAST_STEP_PATH: &str = "sequencer/abort-safety";
const SEQUENCE_START_PATH: &str = "sequencer/head";
const MAX_SEQUENCE_START_BYTES: u64 = 80;
pub const STACK_RESTACK_WORKTREE_DIR_NAME: &str = "ngg-stack-restack";
pub const SHA1_OID_HEX_LEN: usize = 40;
pub const SHA256_OID_HEX_LEN: usize = 64;
pub const MAX_OID_HEX_LEN: usize = SHA256_OID_HEX_LEN;
pub(crate) const UNSUPPORTED_OBJECT_FORMAT: &str = "unsupported repository object format";
const REPOSITORY_OID_MISMATCH: &str = "object ID does not match the repository object format";
const CANONICALIZE_REPOSITORY_PATH_OPERATION: &str = "canonicalize_repository_path";

#[derive(Debug)]
pub(crate) struct GitDirectoryCanonicalizationError {
    path: PathBuf,
    source: std::io::Error,
}

impl GitDirectoryCanonicalizationError {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn source(&self) -> &std::io::Error {
        &self.source
    }
}

pub(crate) fn is_absent(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)
}

pub fn oid_hex_len(format: ObjectFormat) -> Result<usize, git2::Error> {
    match format {
        ObjectFormat::Sha1 => Ok(SHA1_OID_HEX_LEN),
        ObjectFormat::Sha256 => Ok(SHA256_OID_HEX_LEN),
        _ => Err(git2::Error::from_str(UNSUPPORTED_OBJECT_FORMAT)),
    }
}

pub fn repository_zero_oid(repo: &Repository) -> Result<Oid, git2::Error> {
    match repo.object_format() {
        ObjectFormat::Sha1 => Ok(Oid::ZERO_SHA1),
        ObjectFormat::Sha256 => Ok(Oid::ZERO_SHA256),
        _ => Err(git2::Error::from_str(UNSUPPORTED_OBJECT_FORMAT)),
    }
}

pub fn repository_oid_hex_len(repo: &Repository) -> Result<usize, git2::Error> {
    oid_hex_len(repo.object_format())
}

pub fn is_oid_hex_len(len: usize) -> bool {
    len == SHA1_OID_HEX_LEN || len == SHA256_OID_HEX_LEN
}

pub fn is_full_oid_hex(value: &str) -> bool {
    is_oid_hex_len(value.len()) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn is_repository_oid_hex(repo: &Repository, value: &str) -> Result<bool, git2::Error> {
    Ok(value.len() == repository_oid_hex_len(repo)?
        && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

pub fn parse_oid(value: &str) -> Result<Oid, git2::Error> {
    let format =
        if value.len() == SHA256_OID_HEX_LEN { ObjectFormat::Sha256 } else { ObjectFormat::Sha1 };
    Oid::from_str_ext(value, format)
}

pub fn parse_repository_oid(repo: &Repository, value: &str) -> Result<Oid, git2::Error> {
    if !is_repository_oid_hex(repo, value)? {
        return Err(git2::Error::from_str(REPOSITORY_OID_MISMATCH));
    }
    Oid::from_str_ext(value, repo.object_format())
}

pub(crate) fn is_canonical_oid_hex(value: &str) -> bool {
    is_oid_hex_len(value.len())
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn local_branch_name_is_valid(name: &str) -> Result<bool, git2::Error> {
    Ok(!name.starts_with(REF_NAME_PREFIX) && Branch::name_is_valid(name)?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingSequence {
    Pick,
    Revert,
}

pub(crate) fn repository_operation_in_progress(repo: &Repository) -> Result<bool, Error> {
    refuse_open_sequence(repo)?;
    Ok(repo.state() != RepositoryState::Clean)
}

pub(crate) fn refuse_open_sequence(repo: &Repository) -> Result<(), Error> {
    if pending_sequence(repo)?.is_some() {
        let path = repo.path().display();
        return Err(Error::Validation {
            reason: format!(
                "a cherry-pick or revert is still open in {path}: continue it, forget the sequence \
                 (--quit, keeps HEAD and files) or abort it first"
            ),
        });
    }
    Ok(())
}

pub(crate) fn pending_sequence(repo: &Repository) -> Result<Option<PendingSequence>, Error> {
    if repo.state() != RepositoryState::Clean {
        return Ok(None);
    }
    let Some(todo) = sequence_file_start(repo, SEQUENCE_TODO_PATH)? else {
        return Ok(None);
    };
    Ok(match todo.split_whitespace().next() {
        Some(SEQUENCE_PICK) => Some(PendingSequence::Pick),
        Some(SEQUENCE_REVERT) => Some(PendingSequence::Revert),
        _ => None,
    })
}

pub(crate) fn open_sequence(repo: &Repository) -> Result<Option<OpenSequence>, Error> {
    if pending_sequence(repo)?.is_none() {
        return Ok(None);
    }
    let Some(start) = sequence_file_start(repo, SEQUENCE_START_PATH)? else {
        return Ok(Some(OpenSequence::StartMissing));
    };
    if sequence_head_moved(repo)? {
        return Ok(Some(OpenSequence::HeadMoved));
    }
    let failed = |error| git_err(READ_SEQUENCE_OPERATION, error);
    let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?;
    let tree = head.tree().map_err(failed)?;
    let staged = repo.diff_tree_to_index(Some(&tree), None, None).map_err(failed)?;
    Ok(Some(if start.trim() != head.id().to_string() || staged.deltas().len() > 0 {
        OpenSequence::AbortDiscards
    } else {
        OpenSequence::AbortKeeps
    }))
}

pub(crate) fn sequence_head_moved(repo: &Repository) -> Result<bool, Error> {
    let Some(expected) = sequence_file_start(repo, SEQUENCE_LAST_STEP_PATH)? else {
        return Ok(repo.path().join(SEQUENCE_START_PATH).exists());
    };
    match repo.refname_to_id(HEAD_REF) {
        Ok(head) => Ok(head.to_string() != expected.trim()),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
        Err(error) => Err(git_err(READ_SEQUENCE_OPERATION, error)),
    }
}

fn sequence_file_start(repo: &Repository, name: &str) -> Result<Option<String>, Error> {
    let failed = |error: std::io::Error| Error::Git {
        operation: READ_SEQUENCE_OPERATION,
        detail: error.to_string(),
    };
    let file = match File::open(repo.path().join(name)) {
        Ok(file) => file,
        Err(error) if is_absent(&error) => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    let mut start = Vec::new();
    file.take(MAX_SEQUENCE_START_BYTES).read_to_end(&mut start).map_err(failed)?;
    Ok(Some(String::from_utf8_lossy(&start).into_owned()))
}

pub(crate) fn validated_path(path: &str) -> Result<PathBuf, Error> {
    validated_relative_path(path, true)
}

pub(crate) fn validated_diff_path(path: &str) -> Result<PathBuf, Error> {
    validated_relative_path(path, false)
}

fn validated_relative_path(path: &str, reject_controls: bool) -> Result<PathBuf, Error> {
    if path.is_empty() {
        return Err(Error::Validation {
            reason: "path must not be empty or contain NUL".to_string(),
        });
    }
    let decoded = crate::path_identity::decode(path)?;
    if decoded.contains(&0) {
        return Err(Error::Validation {
            reason: "path must not be empty or contain NUL".to_string(),
        });
    }
    if reject_controls
        && decoded.as_slice() == path.as_bytes()
        && decoded.iter().any(u8::is_ascii_control)
    {
        return Err(Error::Validation {
            reason: "path must not contain control characters".to_string(),
        });
    }
    let candidate = Path::new(std::ffi::OsStr::from_bytes(&decoded));
    if candidate.is_absolute() {
        return Err(Error::Validation {
            reason: format!("path '{path}' must be relative to the repository root"),
        });
    }
    for component in candidate.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(Error::Validation {
                reason: format!("path '{path}' contains a disallowed path component"),
            });
        }
    }
    Ok(candidate.to_path_buf())
}

pub const PATHSPEC_MAGIC_MARKER: char = ':';
pub(crate) const PATHSPEC_MAGIC_OPEN: char = '(';
pub(crate) const PATHSPEC_MAGIC_CLOSE: char = ')';
const PATHSPEC_SHORT_MAGIC: [(u8, &str); 3] = [(b'/', "top"), (b'!', "exclude"), (b'^', "exclude")];

pub fn split_pathspec_magic(spec: &str) -> (&str, &str) {
    let Some(rest) = spec.strip_prefix(PATHSPEC_MAGIC_MARKER) else {
        return ("", spec);
    };
    let magic_length = if rest.starts_with(PATHSPEC_MAGIC_OPEN) {
        match rest.find(PATHSPEC_MAGIC_CLOSE) {
            Some(close) => close + 1,
            None => return ("", spec),
        }
    } else {
        let flags = rest.bytes().take_while(|byte| short_magic_word(*byte).is_some()).count();
        flags + usize::from(rest[flags..].starts_with(PATHSPEC_MAGIC_MARKER))
    };
    spec.split_at(1 + magic_length)
}

pub(crate) fn short_magic_word(flag: u8) -> Option<&'static str> {
    PATHSPEC_SHORT_MAGIC.iter().find(|(short, _)| *short == flag).map(|(_, word)| *word)
}

pub(crate) fn validated_pathspec(pathspec: &str) -> Result<Vec<u8>, Error> {
    let (magic, body) = split_pathspec_magic(pathspec);
    let mut validated = magic.as_bytes().to_vec();
    validated.extend(validated_pathspec_body(body)?);
    Ok(validated)
}

fn validated_pathspec_body(pathspec: &str) -> Result<Vec<u8>, Error> {
    if pathspec.is_empty() || pathspec == "." {
        return Ok(Vec::new());
    }
    let decoded = crate::path_identity::decode(pathspec)?;
    if decoded.split(|byte| *byte == b'/').any(|component| component == b".") {
        return Err(Error::Validation {
            reason: format!("path '{pathspec}' contains a disallowed path component"),
        });
    }
    Ok(validated_path(pathspec)?.as_os_str().as_bytes().to_vec())
}

pub(crate) fn validated_repo_path(repo: &Repository, path: &str) -> Result<PathBuf, Error> {
    let relative_path = validated_path(path)?;
    let root = canonical_repository_workdir(repo)?;
    let target = root.join(relative_path);
    let existing_ancestor = nearest_existing_ancestor(&target)?;
    let canonical_ancestor = existing_ancestor.canonicalize().map_err(|err| Error::Validation {
        reason: format!("path '{path}' ancestor cannot be canonicalized: {err}"),
    })?;
    if !canonical_ancestor.starts_with(&root) {
        return Err(Error::Validation {
            reason: format!("path '{path}' resolves outside the repository root"),
        });
    }
    Ok(target)
}

pub(crate) fn validated_index_entry_path(repo: &Repository, path: &str) -> Result<PathBuf, Error> {
    let relative_path = validated_path(path)?;
    validated_index_entry_path_from_relative(repo, path, relative_path)
}

pub(crate) fn validated_diff_index_entry_path(
    repo: &Repository,
    path: &str,
) -> Result<PathBuf, Error> {
    let relative_path = validated_diff_path(path)?;
    validated_index_entry_path_from_relative(repo, path, relative_path)
}

fn validated_index_entry_path_from_relative(
    repo: &Repository,
    path: &str,
    relative_path: PathBuf,
) -> Result<PathBuf, Error> {
    let root = canonical_repository_workdir(repo)?;
    let target = root.join(relative_path);
    let parent = target.parent().ok_or_else(|| Error::Validation {
        reason: format!("path '{path}' has no parent directory"),
    })?;
    let ancestor = nearest_existing_ancestor(parent)?;
    let canonical_ancestor = ancestor.canonicalize().map_err(|err| Error::Validation {
        reason: format!("path '{path}' ancestor cannot be canonicalized: {err}"),
    })?;
    if !canonical_ancestor.starts_with(&root) {
        return Err(Error::Validation {
            reason: format!("path '{path}' resolves outside the repository root"),
        });
    }
    reject_git_directory_path(repo, path, &canonical_ancestor)?;
    reject_git_directory_path(repo, path, &target)?;
    Ok(target)
}

pub(crate) fn canonical_existing_repo_path(
    repo: &Repository,
    path: &str,
) -> Result<PathBuf, Error> {
    let target = validated_repo_path(repo, path)?;
    let canonical_target = target.canonicalize().map_err(|err| Error::Validation {
        reason: format!("path '{path}' cannot be canonicalized: {err}"),
    })?;
    let root = canonical_repository_workdir(repo)?;
    if !canonical_target.starts_with(&root) {
        return Err(Error::Validation {
            reason: format!("path '{path}' resolves outside the repository root"),
        });
    }
    reject_git_directory_path(repo, path, &canonical_target)?;
    reject_non_regular_file(path, &canonical_target)?;
    Ok(canonical_target)
}

pub(crate) fn existing_repo_file_metadata_raw(
    repo: &Repository,
    path_bytes: &[u8],
) -> Result<Option<std::fs::Metadata>, Error> {
    if path_bytes.is_empty() || path_bytes.contains(&0) {
        return Err(Error::Validation {
            reason: "diff path must not be empty or contain NUL".to_string(),
        });
    }
    let path = Path::new(std::ffi::OsStr::from_bytes(path_bytes));
    if path.is_absolute()
        || path.components().any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(Error::Validation {
            reason: "diff path must be relative to the repository root".to_string(),
        });
    }
    let root = canonical_repository_workdir(repo)?;
    let display = path.to_string_lossy();
    let unresolved = root.join(path);
    let mut ancestor = root.clone();
    if let Some(parent) = path.parent() {
        for component in parent.components() {
            ancestor.push(component.as_os_str());
            match ancestor.symlink_metadata() {
                Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
                    return Ok(None);
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(err) => {
                    return Err(Error::Validation {
                        reason: format!("path '{display}' ancestor metadata cannot be read: {err}"),
                    });
                }
            }
        }
    }
    match unresolved.symlink_metadata() {
        Ok(metadata) if metadata.file_type().is_symlink() => return Ok(None),
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(Error::Validation {
                reason: format!("path '{display}' metadata cannot be read: {err}"),
            });
        }
    }
    let target = match unresolved.canonicalize() {
        Ok(target) => target,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let ancestor = nearest_existing_ancestor(&unresolved)?;
            let canonical_ancestor =
                ancestor.canonicalize().map_err(|error| Error::Validation {
                    reason: format!("path '{display}' ancestor cannot be canonicalized: {error}"),
                })?;
            if !canonical_ancestor.starts_with(&root) {
                return Err(Error::Validation {
                    reason: format!("path '{display}' resolves outside the repository root"),
                });
            }
            reject_git_directory_path(repo, &display, &canonical_ancestor)?;
            return Ok(None);
        }
        Err(err) => {
            return Err(Error::Validation {
                reason: format!("path '{display}' cannot be canonicalized: {err}"),
            });
        }
    };
    if !target.starts_with(&root) {
        return Err(Error::Validation {
            reason: format!("path '{display}' resolves outside the repository root"),
        });
    }
    reject_git_directory_path(repo, &display, &target)?;
    let metadata = match std::fs::metadata(&target) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(Error::Validation {
                reason: format!("path '{display}' metadata cannot be read: {err}"),
            });
        }
    };
    if !metadata.is_file() {
        return Ok(None);
    }
    Ok(Some(metadata))
}

pub(crate) fn reject_git_directory_path(
    repo: &Repository,
    path: &str,
    canonical_target: &Path,
) -> Result<(), Error> {
    let (git_directories, common) =
        canonical_git_directories(repo).map_err(|error| Error::Validation {
            reason: format!(
                "repository git directory '{}' cannot be canonicalized: {}",
                error.path().display(),
                error.source()
            ),
        })?;
    for git_dir in git_directories {
        if path_is_within_directory(canonical_target, &git_dir, path)? {
            if repo.is_worktree() && git_dir == common {
                let workdir = canonical_repository_workdir(repo)?;
                let restack_root = common.join(STACK_RESTACK_WORKTREE_DIR_NAME);
                if workdir.parent() == Some(restack_root.as_path())
                    && path_is_within_directory(canonical_target, &workdir, path)?
                {
                    continue;
                }
            }
            return Err(Error::GitDirectoryAccessRefused { path: path.to_string() });
        }
    }
    Ok(())
}

fn path_is_within_directory(
    target: &Path,
    directory: &Path,
    requested: &str,
) -> Result<bool, Error> {
    if path_matches_directory(target, directory, CaseSensitivity::Sensitive) {
        return Ok(true);
    }
    if path_matches_directory(target, directory, CaseSensitivity::Insensitive)
        && probe_case_sensitivity(directory)? == CaseSensitivity::Insensitive
    {
        return Ok(true);
    }
    let directory_metadata = std::fs::metadata(directory).map_err(|error| Error::Validation {
        reason: format!("directory '{}' metadata cannot be read: {error}", directory.display()),
    })?;
    for ancestor in target.ancestors() {
        let metadata = match std::fs::metadata(ancestor) {
            Ok(metadata) => metadata,
            Err(error) if is_absent(&error) => {
                continue;
            }
            Err(error) => {
                return Err(Error::Validation {
                    reason: format!("path '{requested}' metadata cannot be read: {error}"),
                });
            }
        };
        if metadata.is_dir()
            && metadata.dev() == directory_metadata.dev()
            && metadata.ino() == directory_metadata.ino()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn probe_case_sensitivity(directory: &Path) -> Result<CaseSensitivity, Error> {
    let Some(name) = directory.file_name() else {
        return Ok(CaseSensitivity::Sensitive);
    };
    let mut alternate_name = name.as_bytes().to_vec();
    let Some(letter) = alternate_name.iter_mut().find(|byte| byte.is_ascii_alphabetic()) else {
        return Ok(CaseSensitivity::Sensitive);
    };
    *letter = if letter.is_ascii_lowercase() {
        letter.to_ascii_uppercase()
    } else {
        letter.to_ascii_lowercase()
    };
    let alternate = directory.with_file_name(std::ffi::OsString::from_vec(alternate_name));
    let alternate_metadata = match std::fs::metadata(&alternate) {
        Ok(metadata) => metadata,
        Err(error) if is_absent(&error) => {
            return Ok(CaseSensitivity::Sensitive);
        }
        Err(error) => {
            return Err(Error::Validation {
                reason: format!(
                    "directory '{}' metadata cannot be read: {error}",
                    alternate.display()
                ),
            });
        }
    };
    let directory_metadata = std::fs::metadata(directory).map_err(|error| Error::Validation {
        reason: format!("directory '{}' metadata cannot be read: {error}", directory.display()),
    })?;
    if alternate_metadata.dev() == directory_metadata.dev()
        && alternate_metadata.ino() == directory_metadata.ino()
    {
        Ok(CaseSensitivity::Insensitive)
    } else {
        Ok(CaseSensitivity::Sensitive)
    }
}

pub(crate) fn canonical_git_directories(
    repo: &Repository,
) -> Result<(Vec<PathBuf>, PathBuf), GitDirectoryCanonicalizationError> {
    let mut directories = vec![canonicalize_git_directory(repo.path())?];
    let commondir = canonicalize_git_directory(repo.commondir())?;
    if !directories.contains(&commondir) {
        directories.push(commondir.clone());
    }
    Ok((directories, commondir))
}

fn canonicalize_git_directory(path: &Path) -> Result<PathBuf, GitDirectoryCanonicalizationError> {
    path.canonicalize()
        .map_err(|source| GitDirectoryCanonicalizationError { path: path.to_path_buf(), source })
}

fn reject_non_regular_file(path: &str, canonical_target: &Path) -> Result<(), Error> {
    let metadata = std::fs::metadata(canonical_target).map_err(|err| Error::Validation {
        reason: format!("path '{path}' metadata cannot be read: {err}"),
    })?;
    if !metadata.is_file() {
        return Err(Error::NonRegularFileAccessRefused { path: path.to_string() });
    }
    Ok(())
}

pub(crate) fn canonical_input_path(path: &str) -> Result<PathBuf, Error> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err(Error::Validation {
            reason: "repository path must not be empty or contain NUL".to_string(),
        });
    }
    Path::new(path).canonicalize().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
            Error::RepositoryPathUnavailable { path: PathBuf::from(path) }
        }
        std::io::ErrorKind::PermissionDenied => Error::PreviewSourceUnavailable {
            path: PathBuf::from(path),
            reason: shared_errors::PreviewSourceUnavailableReason::PermissionDenied,
        },
        _ => Error::Repo {
            operation: CANONICALIZE_REPOSITORY_PATH_OPERATION,
            path: Some(PathBuf::from(path)),
            detail: err.to_string(),
        },
    })
}

pub(crate) fn validated_oid(value: &str) -> Result<Oid, Error> {
    if value.is_empty() || value.as_bytes().contains(&0) {
        return Err(Error::Validation {
            reason: "commit OID must not be empty or contain NUL".to_string(),
        });
    }
    let oid = parse_oid(value).map_err(|err| Error::Validation {
        reason: format!("commit OID '{value}' is malformed: {err}"),
    })?;
    if oid.to_string() != value {
        return Err(Error::Validation {
            reason: format!("commit OID '{value}' is not canonical full-length hex"),
        });
    }
    Ok(oid)
}

pub fn is_canonical_oid(value: &str) -> bool {
    validated_oid(value).is_ok()
}

pub(crate) fn canonical_oid(value: &str, reason: &'static str) -> Result<Oid, Error> {
    if is_full_oid_hex(value) && !is_canonical_oid_hex(value) {
        return Err(Error::Validation { reason: reason.to_string() });
    }
    let oid = validated_oid(value)?;
    if oid.is_zero() || oid.to_string() != value {
        return Err(Error::Validation { reason: reason.to_string() });
    }
    Ok(oid)
}

#[cfg(test)]
#[path = "../tests/unit/validation.rs"]
mod tests;

pub(crate) fn nearest_existing_ancestor(path: &Path) -> Result<PathBuf, Error> {
    let mut candidate = path.to_path_buf();
    loop {
        if candidate.symlink_metadata().is_ok() {
            return Ok(candidate);
        }
        let parent = candidate.parent().ok_or_else(|| Error::Validation {
            reason: "path has no existing repository ancestor".to_string(),
        })?;
        candidate = parent.to_path_buf();
    }
}

fn canonical_repository_workdir(repo: &Repository) -> Result<PathBuf, Error> {
    let workdir = repo.workdir().ok_or_else(|| Error::Validation {
        reason: "repository has no working directory".to_string(),
    })?;
    workdir.canonicalize().map_err(|err| Error::Validation {
        reason: format!("repository root cannot be canonicalized: {err}"),
    })
}
