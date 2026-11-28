use std::io::Write;

use flate2::{Compression, write::GzEncoder};
use git2::{Oid, Repository};
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::file_inspection::{refused, revision_tree};
use crate::repository::{git_err, open_repository};
use crate::tree_search::collect_entries;

const OPERATION: &str = "archive";
const BLOB_KIND: &str = "blob";
const SYMLINK_MODE: &str = "120000";
const EXECUTABLE_MODE: &str = "100755";
pub const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
const ARCHIVE_TOO_LARGE: &str = "archive exceeds the size limit";
const UNSUPPORTED_FORMAT: &str = "archive format is not supported";
const COMPRESSION_FAILED: &str = "archive compression failed";
const PATH_TOO_LONG: &str = "path does not fit a tar header";
const INVALID_OBJECT_ID: &str = "tree entry has an invalid object id";
const DIRECTORY_SEPARATOR: u8 = b'/';
const BLOCK_BYTES: usize = 512;
const END_OF_ARCHIVE_BLOCKS: usize = 2;
const NAME_RANGE: std::ops::Range<usize> = 0..100;
const MODE_RANGE: std::ops::Range<usize> = 100..108;
const SIZE_RANGE: std::ops::Range<usize> = 124..136;
const MTIME_RANGE: std::ops::Range<usize> = 136..148;
const CHECKSUM_RANGE: std::ops::Range<usize> = 148..156;
const TYPE_OFFSET: usize = 156;
const LINK_RANGE: std::ops::Range<usize> = 157..257;
const MAGIC_RANGE: std::ops::Range<usize> = 257..265;
const PREFIX_RANGE: std::ops::Range<usize> = 345..500;
const USTAR_MAGIC: &[u8; 8] = b"ustar\x0000";
const REGULAR_TYPE: u8 = b'0';
const SYMLINK_TYPE: u8 = b'2';
const REGULAR_PERMISSIONS: u32 = 0o644;
const EXECUTABLE_PERMISSIONS: u32 = 0o755;
const SYMLINK_PERMISSIONS: u32 = 0o777;
const MODE_DIGITS: usize = 7;
const SIZE_DIGITS: usize = 11;
const CHECKSUM_DIGITS: usize = 6;
const CHECKSUM_PLACEHOLDER: u8 = b' ';
const MODIFICATION_TIME: u64 = 0;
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

fn write_octal(block: &mut [u8], range: std::ops::Range<usize>, value: u64, digits: usize) {
    let text = format!("{value:0digits$o}");
    block[range.start..range.start + digits].copy_from_slice(text.as_bytes());
}

fn split_path(path: &str) -> Result<(&[u8], &[u8]), Error> {
    let bytes = path.as_bytes();
    if bytes.len() <= NAME_RANGE.len() {
        return Ok((&[], bytes));
    }
    bytes
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == DIRECTORY_SEPARATOR)
        .map(|(index, _)| (&bytes[..index], &bytes[index + 1..]))
        .find(|(prefix, name)| prefix.len() <= PREFIX_RANGE.len() && name.len() <= NAME_RANGE.len())
        .ok_or_else(|| refused(path, PATH_TOO_LONG))
}

fn header(path: &str, mode: &str, link: &[u8], size: usize) -> Result<[u8; BLOCK_BYTES], Error> {
    let (prefix, name) = split_path(path)?;
    if link.len() > LINK_RANGE.len() {
        return Err(refused(path, PATH_TOO_LONG));
    }
    let (type_flag, permissions) = match mode {
        SYMLINK_MODE => (SYMLINK_TYPE, SYMLINK_PERMISSIONS),
        EXECUTABLE_MODE => (REGULAR_TYPE, EXECUTABLE_PERMISSIONS),
        _ => (REGULAR_TYPE, REGULAR_PERMISSIONS),
    };
    let mut block = [0_u8; BLOCK_BYTES];
    block[NAME_RANGE.start..NAME_RANGE.start + name.len()].copy_from_slice(name);
    block[PREFIX_RANGE.start..PREFIX_RANGE.start + prefix.len()].copy_from_slice(prefix);
    block[LINK_RANGE.start..LINK_RANGE.start + link.len()].copy_from_slice(link);
    write_octal(&mut block, MODE_RANGE, u64::from(permissions), MODE_DIGITS);
    write_octal(&mut block, SIZE_RANGE, size as u64, SIZE_DIGITS);
    write_octal(&mut block, MTIME_RANGE, MODIFICATION_TIME, SIZE_DIGITS);
    block[TYPE_OFFSET] = type_flag;
    block[MAGIC_RANGE].copy_from_slice(USTAR_MAGIC);
    block[CHECKSUM_RANGE].fill(CHECKSUM_PLACEHOLDER);
    let checksum: u32 = block.iter().map(|byte| u32::from(*byte)).sum();
    write_octal(&mut block, CHECKSUM_RANGE, u64::from(checksum), CHECKSUM_DIGITS);
    block[CHECKSUM_RANGE.start + CHECKSUM_DIGITS] = 0;
    Ok(block)
}

fn append_entry(
    repo: &Repository,
    archive: &mut Vec<u8>,
    path: &str,
    mode: &str,
    oid: &str,
) -> Result<(), Error> {
    let oid = Oid::from_str(oid).map_err(|_| refused(path, INVALID_OBJECT_ID))?;
    let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
    let content = blob.content();
    let is_symlink = mode == SYMLINK_MODE;
    let (link, body) = if is_symlink { (content, &[][..]) } else { (&[][..], content) };
    let block = header(path, mode, link, body.len())?;
    let padded = body.len().div_ceil(BLOCK_BYTES) * BLOCK_BYTES;
    if archive.len() + BLOCK_BYTES + padded > MAX_ARCHIVE_BYTES {
        return Err(refused(path, ARCHIVE_TOO_LARGE));
    }
    archive.extend_from_slice(&block);
    archive.extend_from_slice(body);
    archive.resize(archive.len() + padded - body.len(), 0);
    Ok(())
}

pub fn archive_tree(
    repo_path: &str,
    revision: &str,
    format: ArchiveFormat,
) -> Result<TreeArchive, Error> {
    let repo = open_repository(repo_path)?;
    let tree = revision_tree(&repo, revision)?;
    let mut archive = Vec::new();
    for entry in collect_entries(&tree, "", true)? {
        if entry.kind == BLOB_KIND {
            append_entry(&repo, &mut archive, &entry.path, &entry.mode, &entry.oid)?;
        }
    }
    archive.resize(archive.len() + END_OF_ARCHIVE_BLOCKS * BLOCK_BYTES, 0);
    let bytes = match format {
        ArchiveFormat::Tar => archive,
        ArchiveFormat::TarGz => {
            let failed = |_| refused(revision, COMPRESSION_FAILED);
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&archive).map_err(failed)?;
            encoder.finish().map_err(failed)?
        }
    };
    Ok(TreeArchive { bytes })
}
