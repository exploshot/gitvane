use std::borrow::Cow;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

use flate2::{Compression, write::GzEncoder};
use git2::{AttrCheckFlags, AttrValue, Index, ObjectType, Repository, Tree};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::remote_protocol::MAX_RESPONSE_BYTES;
use tar::{Builder, EntryType, Header};

use crate::file_inspection::{refused, revision_tree, walk_entries};
use crate::log_text::{ExportSubstitution, LogText};
use crate::open_change::require_not_ending;
use crate::repository::{git_err, open_repository};
use crate::revision::revparse_peeled;
use crate::tree_search::{MAX_TREE_ENTRIES, TREE_TOO_LARGE};

const OPERATION: &str = "archive";
const EXPORT_IGNORE_ATTRIBUTE: &str = "export-ignore";
const EXPORT_SUBST_ATTRIBUTE: &str = "export-subst";
const SYMLINK_MODE: u32 = 0o120000;
const PERMISSION_MASK: u32 = 0o777;
const JSON_BYTE_EXPANSION: usize = 4;
pub const MAX_ARCHIVE_BYTES: usize = MAX_RESPONSE_BYTES / JSON_BYTE_EXPANSION;
const MAX_ARCHIVE_INPUT_BYTES: usize = 256 * 1024 * 1024;
const ARCHIVE_INPUT_TOO_LARGE: &str = "archive input exceeds the size limit";
const MAX_SUBSTITUTION_GROWTH_BYTES: usize = MAX_ARCHIVE_BYTES;
const ARCHIVE_TOO_LARGE: &str = "archive exceeds the size limit";
const UNSUPPORTED_FORMAT: &str = "archive format is not supported";
const UNSAFE_ENTRY_PATH: &str = "tree entry path escapes the archive root";
const NON_UTF8_SYMLINK_TARGET: &str = "symlink target is not valid UTF-8";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArchiveFormat {
    #[serde(rename = "tar")]
    Tar,
    #[serde(rename = "tar.gz")]
    TarGz,
}

impl ArchiveFormat {
    pub fn parse(name: &str) -> Result<Self, Error> {
        serde_json::from_value(name.into()).map_err(|_| refused(name, UNSUPPORTED_FORMAT))
    }
}

fn io_failure(revision: &str) -> impl Fn(io::Error) -> Error + '_ {
    move |error| match error.kind() {
        io::ErrorKind::FileTooLarge => refused(revision, ARCHIVE_TOO_LARGE),
        io::ErrorKind::QuotaExceeded => refused(revision, ARCHIVE_INPUT_TOO_LARGE),
        _ => Error::Repo { operation: OPERATION, path: None, detail: error.to_string() },
    }
}

fn read_attributes_from(repo: &Repository, tree: &Tree<'_>) -> Result<(), Error> {
    let failed = |error| git_err(OPERATION, error);
    let mut index = Index::new().map_err(failed)?;
    index.read_tree(tree).map_err(failed)?;
    repo.set_index(&mut index).map_err(failed)
}

fn attribute_set(repo: &Repository, path: &[u8], name: &str) -> Result<bool, Error> {
    let candidate = Path::new(OsStr::from_bytes(path));
    let value = repo
        .get_attr_bytes(candidate, name, AttrCheckFlags::INDEX_ONLY)
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(matches!(AttrValue::from_bytes(value), AttrValue::True))
}

fn export_ignored(repo: &Repository, path: &[u8]) -> Result<bool, Error> {
    let folders =
        path.iter().enumerate().filter(|(_, byte)| **byte == b'/').map(|(end, _)| end + 1);
    for end in folders.chain([path.len()]) {
        if attribute_set(repo, &path[..end], EXPORT_IGNORE_ATTRIBUTE)? {
            return Ok(true);
        }
    }
    Ok(false)
}

struct CappedWriter<W>(W, usize, usize, io::ErrorKind);

impl<W: Write> Write for CappedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.1.saturating_add(buf.len()) > self.2 {
            return Err(self.3.into());
        }
        self.0.write(buf).inspect(|accepted| self.1 += accepted)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

struct Bounds {
    entries: usize,
    input: usize,
    output: usize,
}

const REPLY_BOUNDS: Bounds =
    Bounds { entries: MAX_TREE_ENTRIES, input: MAX_ARCHIVE_INPUT_BYTES, output: MAX_ARCHIVE_BYTES };
const FILE_BOUNDS: Bounds = Bounds { entries: usize::MAX, input: usize::MAX, output: usize::MAX };

fn write_archive<W: Write>(
    repo_path: &str,
    revision: &str,
    entry_limit: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    sink: W,
) -> Result<(W, Vec<String>), Error> {
    let repo = open_repository(repo_path)?;
    let tree = revision_tree(&repo, revision)?;
    let entries = walk_entries(
        &repo,
        &tree,
        true,
        entry_limit,
        OPERATION,
        refused("", TREE_TOO_LARGE),
        |path, item| {
            (item.kind() == Some(ObjectType::Blob))
                .then(|| (path.to_vec(), item.filemode().cast_unsigned(), item.id()))
        },
    )?;
    read_attributes_from(&repo, &tree)?;
    let commit = match revparse_peeled(&repo, revision, ObjectType::Commit) {
        Ok(commit) => Some(commit.id()),
        Err(Error::RevisionNotCommit { .. }) => None,
        Err(error) => return Err(error),
    };
    let running = || -> Result<(), Error> {
        require_not_ending(OPERATION)?;
        checkpoint()
    };
    let mut substitution = None;
    let mut kept_unknown = Vec::new();
    let mut builder = Builder::new(sink);
    for (raw, mode, oid) in entries.into_iter().flatten() {
        let path = Path::new(OsStr::from_bytes(&raw));
        let display = String::from_utf8_lossy(&raw);
        if !path.components().all(|part| matches!(part, Component::Normal(_))) {
            return Err(refused(&display, UNSAFE_ENTRY_PATH));
        }
        if export_ignored(&repo, &raw)? {
            continue;
        }
        let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
        let content = match commit {
            Some(commit)
                if mode != SYMLINK_MODE && attribute_set(&repo, &raw, EXPORT_SUBST_ATTRIBUTE)? =>
            {
                let reader = match substitution.take() {
                    Some(reader) => reader,
                    None => {
                        let log = LogText::new(&repo, true)?;
                        ExportSubstitution::new(log, repo_path, commit, &running)?
                    }
                };
                let limit = blob.content().len().saturating_add(MAX_SUBSTITUTION_GROWTH_BYTES);
                let expanded = substitution
                    .insert(reader)
                    .substitute(blob.content(), limit)?
                    .ok_or_else(|| refused(&display, ARCHIVE_TOO_LARGE))?;
                if expanded.unknown.is_some() {
                    kept_unknown.push(display.to_string());
                }
                Cow::Owned(expanded.content)
            }
            _ => Cow::Borrowed(blob.content()),
        };
        let mut header = Header::new_gnu();
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        if mode == SYMLINK_MODE {
            let target = std::str::from_utf8(&content)
                .map_err(|_| refused(&display, NON_UTF8_SYMLINK_TARGET))?;
            header.set_entry_type(EntryType::Symlink);
            header.set_mode(PERMISSION_MASK);
            header.set_size(0);
            builder.append_link(&mut header, path, target).map_err(io_failure(revision))?;
            continue;
        }
        header.set_entry_type(EntryType::Regular);
        header.set_mode(mode & PERMISSION_MASK);
        header.set_size(content.len() as u64);
        builder.append_data(&mut header, path, content.as_ref()).map_err(io_failure(revision))?;
    }
    Ok((builder.into_inner().map_err(io_failure(revision))?, kept_unknown))
}

fn encode<W: Write>(
    repo_path: &str,
    revision: &str,
    format: ArchiveFormat,
    bounds: &Bounds,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    sink: W,
) -> Result<(W, Vec<String>), Error> {
    let output = CappedWriter(sink, 0, bounds.output, io::ErrorKind::FileTooLarge);
    match format {
        ArchiveFormat::Tar => {
            let (output, kept_unknown) =
                write_archive(repo_path, revision, bounds.entries, checkpoint, output)?;
            Ok((output.0, kept_unknown))
        }
        ArchiveFormat::TarGz => {
            let encoder = GzEncoder::new(output, Compression::default());
            let input = CappedWriter(encoder, 0, bounds.input, io::ErrorKind::QuotaExceeded);
            let (input, kept_unknown) =
                write_archive(repo_path, revision, bounds.entries, checkpoint, input)?;
            Ok((input.0.finish().map_err(io_failure(revision))?.0, kept_unknown))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedTree {
    pub bytes: Vec<u8>,
    #[serde(default)]
    pub kept_unknown: Vec<String>,
}

pub fn archive_tree(
    repo_path: &str,
    revision: &str,
    format: ArchiveFormat,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<ArchivedTree, Error> {
    let (bytes, kept_unknown) =
        encode(repo_path, revision, format, &REPLY_BOUNDS, checkpoint, Vec::new())?;
    Ok(ArchivedTree { bytes, kept_unknown })
}

pub fn archive_tree_into<W: Write>(
    repo_path: &str,
    revision: &str,
    format: ArchiveFormat,
    sink: W,
) -> Result<(W, Vec<String>), Error> {
    encode(repo_path, revision, format, &FILE_BOUNDS, &|| Ok(()), sink)
}
