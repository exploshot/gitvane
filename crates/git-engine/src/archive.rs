use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

use flate2::{Compression, write::GzEncoder};
use git2::{ObjectType, Repository};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::remote_protocol::MAX_RESPONSE_BYTES;
use tar::{Builder, EntryType, Header};

use crate::file_inspection::{refused, revision_tree, walk_entries};
use crate::repository::{git_err, open_repository};
use crate::tree_search::{MAX_TREE_ENTRIES, TREE_TOO_LARGE};

const OPERATION: &str = "archive";
const SYMLINK_MODE: u32 = 0o120000;
const PERMISSION_MASK: u32 = 0o777;
const JSON_BYTE_EXPANSION: usize = 4;
pub const MAX_ARCHIVE_BYTES: usize = MAX_RESPONSE_BYTES / JSON_BYTE_EXPANSION;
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
        match name {
            "tar" => Ok(Self::Tar),
            "tar.gz" => Ok(Self::TarGz),
            _ => Err(refused(name, UNSUPPORTED_FORMAT)),
        }
    }
}

fn io_failure(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::FileTooLarge {
        return refused(OPERATION, ARCHIVE_TOO_LARGE);
    }
    Error::Repo { operation: OPERATION, path: None, detail: error.to_string() }
}

struct CappedWriter<W>(W, usize);

impl<W: Write> Write for CappedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.1.saturating_add(buf.len()) > MAX_ARCHIVE_BYTES {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, ARCHIVE_TOO_LARGE));
        }
        self.0.write(buf).inspect(|accepted| self.1 += accepted)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn write_archive<W: Write>(repo: &Repository, tree: &git2::Tree<'_>, sink: W) -> Result<W, Error> {
    let entries = walk_entries(
        tree,
        true,
        MAX_TREE_ENTRIES,
        OPERATION,
        refused("", TREE_TOO_LARGE),
        |root, item| {
            (item.kind() == Some(ObjectType::Blob)).then(|| {
                let path = [root.as_bytes(), item.name_bytes()].concat();
                (path, item.filemode().cast_unsigned(), item.id())
            })
        },
    )?;
    let mut builder = Builder::new(sink);
    for (raw, mode, oid) in entries.into_iter().flatten() {
        let path = Path::new(OsStr::from_bytes(&raw));
        let display = String::from_utf8_lossy(&raw);
        if !path.components().all(|part| matches!(part, Component::Normal(_))) {
            return Err(refused(&display, UNSAFE_ENTRY_PATH));
        }
        let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
        let content = blob.content();
        let mut header = Header::new_gnu();
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        if mode == SYMLINK_MODE {
            let target = std::str::from_utf8(content)
                .map_err(|_| refused(&display, NON_UTF8_SYMLINK_TARGET))?;
            header.set_entry_type(EntryType::Symlink);
            header.set_mode(PERMISSION_MASK);
            header.set_size(0);
            builder.append_link(&mut header, path, target).map_err(io_failure)?;
            continue;
        }
        header.set_entry_type(EntryType::Regular);
        header.set_mode(mode & PERMISSION_MASK);
        header.set_size(content.len() as u64);
        builder.append_data(&mut header, path, content).map_err(io_failure)?;
    }
    builder.into_inner().map_err(io_failure)
}

pub fn archive_tree(
    repo_path: &str,
    revision: &str,
    format: ArchiveFormat,
) -> Result<Vec<u8>, Error> {
    let repo = open_repository(repo_path)?;
    let tree = revision_tree(&repo, revision)?;
    match format {
        ArchiveFormat::Tar => Ok(write_archive(&repo, &tree, CappedWriter(Vec::new(), 0))?.0),
        ArchiveFormat::TarGz => {
            let encoder = GzEncoder::new(CappedWriter(Vec::new(), 0), Compression::default());
            let input = write_archive(&repo, &tree, CappedWriter(encoder, 0))?;
            Ok(input.0.finish().map_err(io_failure)?.0)
        }
    }
}
