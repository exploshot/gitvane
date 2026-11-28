use std::io::Write;

use flate2::{Compression, write::GzEncoder};
use git2::{Oid, Repository};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::remote_protocol::MAX_RESPONSE_BYTES;
use tar::{Builder, EntryType, Header};

use crate::file_inspection::{refused, revision_tree};
use crate::repository::{git_err, open_repository};
use crate::tree_search::collect_entries;
use crate::validation::validated_diff_path;

const OPERATION: &str = "archive";
const BLOB_KIND: &str = "blob";
const SYMLINK_MODE: &str = "120000";
const EXECUTABLE_MODE: &str = "100755";
const JSON_BYTE_EXPANSION: usize = 4;
pub const MAX_ARCHIVE_BYTES: usize = MAX_RESPONSE_BYTES / JSON_BYTE_EXPANSION;
const ARCHIVE_TOO_LARGE: &str = "archive exceeds the size limit";
const UNSUPPORTED_FORMAT: &str = "archive format is not supported";
const INVALID_OBJECT_ID: &str = "tree entry has an invalid object id";
const REGULAR_PERMISSIONS: u32 = 0o644;
const EXECUTABLE_PERMISSIONS: u32 = 0o755;
const SYMLINK_PERMISSIONS: u32 = 0o777;
const TAR_FORMAT: &str = "tar";
const TAR_GZ_FORMAT: &str = "tar.gz";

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
            TAR_FORMAT => Ok(Self::Tar),
            TAR_GZ_FORMAT => Ok(Self::TarGz),
            _ => Err(refused(name, UNSUPPORTED_FORMAT)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeArchive {
    pub bytes: Vec<u8>,
}

fn io_failure(error: std::io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: None, detail: error.to_string() }
}

fn append_entry(
    repo: &Repository,
    builder: &mut Builder<Vec<u8>>,
    path: &str,
    mode: &str,
    oid: &str,
) -> Result<(), Error> {
    validated_diff_path(path)?;
    let oid = Oid::from_str(oid).map_err(|_| refused(path, INVALID_OBJECT_ID))?;
    let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
    let content = blob.content();
    if builder.get_ref().len().saturating_add(content.len()) > MAX_ARCHIVE_BYTES {
        return Err(refused(path, ARCHIVE_TOO_LARGE));
    }
    let mut header = Header::new_gnu();
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    if mode == SYMLINK_MODE {
        let target = std::str::from_utf8(content).map_err(|_| refused(path, INVALID_OBJECT_ID))?;
        header.set_entry_type(EntryType::Symlink);
        header.set_mode(SYMLINK_PERMISSIONS);
        header.set_size(0);
        return builder.append_link(&mut header, path, target).map_err(io_failure);
    }
    header.set_entry_type(EntryType::Regular);
    header.set_mode(if mode == EXECUTABLE_MODE {
        EXECUTABLE_PERMISSIONS
    } else {
        REGULAR_PERMISSIONS
    });
    header.set_size(content.len() as u64);
    builder.append_data(&mut header, path, content).map_err(io_failure)
}

pub fn archive_tree(
    repo_path: &str,
    revision: &str,
    format: ArchiveFormat,
) -> Result<TreeArchive, Error> {
    let repo = open_repository(repo_path)?;
    let tree = revision_tree(&repo, revision)?;
    let entries = collect_entries(&tree, "", true)?;
    let mut builder = Builder::new(Vec::new());
    for entry in entries.iter().filter(|entry| entry.kind == BLOB_KIND) {
        append_entry(&repo, &mut builder, &entry.path, &entry.mode, &entry.oid)?;
    }
    let archive = builder.into_inner().map_err(io_failure)?;
    let bytes = match format {
        ArchiveFormat::Tar => archive,
        ArchiveFormat::TarGz => {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&archive).map_err(io_failure)?;
            encoder.finish().map_err(io_failure)?
        }
    };
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err(refused(revision, ARCHIVE_TOO_LARGE));
    }
    Ok(TreeArchive { bytes })
}
