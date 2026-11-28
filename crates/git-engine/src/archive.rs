use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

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
const NON_UTF8_SYMLINK_TARGET: &str = "symlink target is not valid UTF-8";
const TAR_FORMAT: &str = "tar";
const TAR_GZ_FORMAT: &str = "tar.gz";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArchiveFormat {
    Tar,
    TarGz,
}

impl ArchiveFormat {
    pub fn parse(name: &str) -> Result<Self, Error> {
        match name {
            TAR_FORMAT => Ok(Self::Tar),
            TAR_GZ_FORMAT => Ok(Self::TarGz),
            _ => Err(refused(name, UNSUPPORTED_FORMAT)),
        }
    }
}

fn io_failure(error: io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: None, detail: error.to_string() }
}

struct CappedWriter {
    bytes: Vec<u8>,
}

impl Write for CappedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.bytes.len().saturating_add(buf.len()) > MAX_ARCHIVE_BYTES {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, ARCHIVE_TOO_LARGE));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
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
        let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
        let content = blob.content();
        let mut header = Header::new_gnu();
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        if mode == SYMLINK_MODE {
            let target = std::str::from_utf8(content)
                .map_err(|_| refused(&String::from_utf8_lossy(&raw), NON_UTF8_SYMLINK_TARGET))?;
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
    let sink = CappedWriter { bytes: Vec::new() };
    let bytes = match format {
        ArchiveFormat::Tar => write_archive(&repo, &tree, sink)?.bytes,
        ArchiveFormat::TarGz => {
            let encoder =
                write_archive(&repo, &tree, GzEncoder::new(sink, Compression::default()))?;
            encoder.finish().map_err(io_failure)?.bytes
        }
    };
    Ok(bytes)
}
