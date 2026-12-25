use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use git2::{AttrCheckFlags, AttrValue, FileMode, IndexTime, Repository};
use shared_errors::Error;

use crate::checkout_filters::recovery_path;
use crate::repository::git_err;
use crate::worktree_encoding::{encode, is_default};

const OPERATION: &str = "checkout_encoding";
const ENCODING_ATTRIBUTE: &str = "working-tree-encoding";
const FILE_MODES: [FileMode; 2] = [FileMode::Blob, FileMode::BlobExecutable];
const UNNAMED_ENCODING: &str = "a working-tree-encoding without a name";
const NON_UTF8_PATH: &str = "a path with a working-tree-encoding is not UTF-8";
const NOT_A_FILE: &str = "the checked out path is not a file";
const UNSUPPORTED: &str =
    "this working-tree-encoding is unknown or cannot hold the text; the file stays UTF-8";

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn unencoded(path: &str, detail: impl std::fmt::Display) -> Error {
    Error::Git { operation: OPERATION, detail: format!("{path}: {detail}") }
}

pub(crate) fn encode_checked_out_files(
    repository: &Repository,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let mut index = repository.index().map_err(failed)?;
    let files = FILE_MODES.map(u32::from);
    let entries: Vec<_> = index.iter().filter(|entry| files.contains(&entry.mode)).collect();
    let mut first_failure = None;
    let mut rewritten = false;
    for mut entry in entries {
        checkpoint()?;
        let path = Path::new(OsStr::from_bytes(&entry.path));
        let value = repository
            .get_attr_bytes(path, ENCODING_ATTRIBUTE, AttrCheckFlags::FILE_THEN_INDEX)
            .map_err(failed)?;
        let label = match AttrValue::from_bytes(value) {
            AttrValue::Unspecified | AttrValue::False => continue,
            AttrValue::String(label) if label.is_empty() || is_default(label) => continue,
            AttrValue::String(label) => Ok(label),
            AttrValue::True | AttrValue::Bytes(_) => Err(UNNAMED_ENCODING),
        };
        let encoded = path
            .to_str()
            .ok_or_else(|| unencoded(&path.to_string_lossy(), NON_UTF8_PATH))
            .and_then(|path| {
                let label = label.map_err(|detail| unencoded(path, detail))?;
                encode_file(repository, path, label)
            });
        match encoded {
            Ok(metadata) => {
                entry.ctime = IndexTime::new(metadata.ctime() as i32, metadata.ctime_nsec() as u32);
                entry.mtime = IndexTime::new(metadata.mtime() as i32, metadata.mtime_nsec() as u32);
                entry.dev = metadata.dev() as u32;
                entry.ino = metadata.ino() as u32;
                entry.uid = metadata.uid();
                entry.gid = metadata.gid();
                entry.file_size = metadata.size() as u32;
                index.add(&entry).map_err(failed)?;
                rewritten = true;
            }
            Err(error) => {
                first_failure.get_or_insert(error);
            }
        }
    }
    if rewritten {
        index.write().map_err(failed)?;
    }
    match first_failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn encode_file(repository: &Repository, path: &str, label: &str) -> Result<fs::Metadata, Error> {
    let io = |error: std::io::Error| unencoded(path, error);
    let file = recovery_path(repository, path)?;
    if !fs::symlink_metadata(&file).map_err(io)?.is_file() {
        return Err(unencoded(path, NOT_A_FILE));
    }
    let content = fs::read(&file).map_err(io)?;
    let encoded = encode(label, &content)
        .ok_or_else(|| unencoded(path, format_args!("'{label}': {UNSUPPORTED}")))?;
    if !content.is_empty() {
        fs::write(&file, encoded).map_err(io)?;
    }
    fs::symlink_metadata(&file).map_err(io)
}
