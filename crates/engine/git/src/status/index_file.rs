use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use git2::{
    FileMode, Index, IndexEntry, IndexEntryExtendedFlag, IndexEntryFlag, ObjectFormat, Oid,
    Repository,
};
use shared_errors::Error;

use super::{STATUS_INDEX_OPERATION, file_error};
use crate::repository::{git_err, index_path, open_repository_path};

const SIGNATURE: &[u8] = b"DIRC";
const WORD_BYTES: usize = 4;
const FLAG_BYTES: usize = 2;
const ALIGNMENT_BYTES: usize = 8;
const VERSIONS: std::ops::RangeInclusive<u32> = 2..=4;
const COMPRESSED_VERSION: u32 = 4;
const ASSUME_UNCHANGED: u16 = 0x8000;
const EXTENDED: u16 = 0x4000;
const STAGE_MASK: u16 = 0x3000;
const STAGE_SHIFT: u16 = 12;
const SKIP_WORKTREE: u16 = 0x4000;
const INTENT_TO_ADD: u16 = 0x2000;
const VARINT_CONTINUES: u8 = 0x80;
const VARINT_VALUE: u8 = 0x7f;
const VARINT_BITS: u32 = 7;
const TREE_EXTENSION: &[u8] = b"TREE";
const SPLIT_EXTENSION: &[u8] = b"link";
const SPARSE_EXTENSION: &[u8] = b"sdir";
const SHARED_INDEX_PREFIX: &str = "sharedindex.";
const INVALID_CACHED_TREE: &str = "-1";
const DAMAGED: &str = "the index file is damaged";
const UNSORTED: &str = "the index file is damaged: its entries are not in order";
const TOO_DEEP: &str = "directories are nested too deep";
pub(super) const MAX_TREE_DEPTH: usize = 2048;
const UNKNOWN_EXTENSION: &str = "the index file has an extension that is not supported";
const UNSUPPORTED_VERSION: &str = "the index file has an unsupported version";
const UNSUPPORTED_FORMAT: &str = "the repository has an unsupported object format";
const SHA1_BYTES: usize = 20;
const SHA256_BYTES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stat {
    pub(super) mtime: (u32, u32),
    pub(super) ctime: (u32, u32),
    pub(super) dev: u32,
    pub(super) ino: u32,
    pub(super) uid: u32,
    pub(super) gid: u32,
    pub(super) size: u32,
}

impl Stat {
    pub(crate) fn of(metadata: &std::fs::Metadata) -> Self {
        let size = metadata.len() as u32;
        Self {
            mtime: (metadata.mtime() as u32, metadata.mtime_nsec() as u32),
            ctime: (metadata.ctime() as u32, metadata.ctime_nsec() as u32),
            dev: metadata.dev() as u32,
            ino: metadata.ino() as u32,
            uid: metadata.uid(),
            gid: metadata.gid(),
            size: if size == 0 && metadata.len() != 0 { 1 << (u32::BITS - 1) } else { size },
        }
    }
}

pub(super) struct Entry {
    pub(super) path: Vec<u8>,
    pub(super) id: Oid,
    pub(super) mode: u32,
    pub(super) stat: Stat,
    pub(super) stage: u16,
    pub(super) assume_unchanged: bool,
    pub(super) skip_worktree: bool,
    pub(super) intent_to_add: bool,
}

pub(super) struct CachedTree {
    pub(super) name: Vec<u8>,
    pub(super) valid: Option<(usize, Oid)>,
    pub(super) children: Vec<CachedTree>,
}

#[derive(Default)]
pub(super) struct IndexFile {
    pub(super) entries: Vec<Entry>,
    pub(super) cached_tree: Option<CachedTree>,
    pub(super) written: (u32, u32),
}

struct Content {
    entries: Vec<Entry>,
    cached_tree: Option<CachedTree>,
    shared: Option<Oid>,
    sparse: bool,
}

pub(crate) fn shared_index_name(
    bytes: &[u8],
    format: ObjectFormat,
) -> Result<Option<String>, Error> {
    let shared = Reader::of(bytes, format)?.content()?.shared;
    Ok(shared.map(|id| format!("{SHARED_INDEX_PREFIX}{id}")))
}

pub(crate) fn is_plain_index(path: &Path, format: ObjectFormat) -> Result<bool, Error> {
    let bytes = std::fs::read(path).map_err(|error| file_error(path, error))?;
    let content = Reader::of(&bytes, format)?.content()?;
    Ok(content.shared.is_none() && !content.sparse)
}

impl IndexFile {
    pub(super) fn read(repo: &Repository) -> Result<Self, Error> {
        crate::own_head::require_own(repo)?;
        let path = &index_path(repo);
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(file_error(path, error)),
        };
        let written = Stat::of(&file.metadata().map_err(|error| file_error(path, error))?).mtime;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes)
            .map_err(|error| file_error(path, error))?;
        let content = Reader::of(&bytes, repo.object_format())?.content()?;
        let mut index =
            Self { entries: content.entries, cached_tree: content.cached_tree, written };
        if content.shared.is_some() || content.sparse {
            index.entries = whole_entries(repo, path)?;
            let now = std::fs::metadata(path).map_err(|error| file_error(path, error))?;
            let read = file.metadata().map_err(|error| file_error(path, error))?;
            if content.sparse || Stat::of(&now) != Stat::of(&read) {
                index.cached_tree = None;
            }
        }
        index.require_order()?;
        Ok(index)
    }

    fn require_order(&self) -> Result<(), Error> {
        let named = self.entries.first().is_none_or(|entry| !entry.path.is_empty());
        let ascends =
            |pair: &[Entry]| (&pair[0].path, pair[0].stage) < (&pair[1].path, pair[1].stage);
        let is_folder = |entry: &Entry| entry.mode == u32::from(FileMode::Tree);
        if named && self.entries.windows(2).all(ascends) && !self.entries.iter().any(is_folder) {
            return Ok(());
        }
        Err(damaged(UNSORTED))
    }

    pub(super) fn is_racy(&self, stat: &Stat) -> bool {
        self.written <= stat.mtime
    }

    pub(super) fn contains(&self, path: &[u8]) -> bool {
        let start = self.entries.partition_point(|entry| entry.path.as_slice() < path);
        self.entries.get(start).is_some_and(|entry| entry.path == path)
    }

    pub(super) fn under(&self, within: Range<usize>, prefix: &[u8]) -> Range<usize> {
        let entries = &self.entries[within.clone()];
        let start = entries.partition_point(|entry| entry.path.as_slice() < prefix);
        let length = entries[start..].partition_point(|entry| entry.path.starts_with(prefix));
        within.start + start..within.start + start + length
    }
}

fn whole_entries(repo: &Repository, path: &Path) -> Result<Vec<Entry>, Error> {
    let failed = |error| git_err(STATUS_INDEX_OPERATION, error);
    let opened = open_repository_path(repo.path())?;
    let mut index = Index::open_ext(path, repo.object_format()).map_err(failed)?;
    opened.set_index(&mut index).map_err(failed)?;
    let mut entries: Vec<_> = index.iter().map(Entry::from).collect();
    entries
        .sort_unstable_by(|left, right| (&left.path, left.stage).cmp(&(&right.path, right.stage)));
    Ok(entries)
}

impl From<IndexEntry> for Entry {
    fn from(entry: IndexEntry) -> Self {
        let extended = IndexEntryExtendedFlag::from_bits_truncate(entry.flags_extended);
        Self {
            path: entry.path,
            id: entry.id,
            mode: entry.mode,
            stat: Stat {
                mtime: (entry.mtime.seconds() as u32, entry.mtime.nanoseconds()),
                ctime: (entry.ctime.seconds() as u32, entry.ctime.nanoseconds()),
                dev: entry.dev,
                ino: entry.ino,
                uid: entry.uid,
                gid: entry.gid,
                size: entry.file_size,
            },
            stage: (entry.flags & STAGE_MASK) >> STAGE_SHIFT,
            assume_unchanged: entry.flags & IndexEntryFlag::VALID.bits() != 0,
            skip_worktree: extended.contains(IndexEntryExtendedFlag::SKIP_WORKTREE),
            intent_to_add: extended.contains(IndexEntryExtendedFlag::INTENT_TO_ADD),
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    id_bytes: usize,
}

impl<'a> Reader<'a> {
    fn of(bytes: &'a [u8], format: ObjectFormat) -> Result<Self, Error> {
        let id_bytes = match format {
            ObjectFormat::Sha1 => SHA1_BYTES,
            ObjectFormat::Sha256 => SHA256_BYTES,
            _ => return Err(damaged(UNSUPPORTED_FORMAT)),
        };
        let body = bytes
            .len()
            .checked_sub(id_bytes)
            .and_then(|end| bytes.get(..end))
            .ok_or_else(|| damaged(DAMAGED))?;
        Ok(Self { bytes: body, at: 0, id_bytes })
    }

    fn content(&mut self) -> Result<Content, Error> {
        if self.take(SIGNATURE.len())? != SIGNATURE {
            return Err(damaged(DAMAGED));
        }
        let version = self.word()?;
        if !VERSIONS.contains(&version) {
            return Err(damaged(UNSUPPORTED_VERSION));
        }
        let count = self.word()? as usize;
        let mut entries: Vec<Entry> = Vec::with_capacity(count.min(self.bytes.len()));
        for _ in 0..count {
            let previous = match entries.last() {
                Some(entry) => entry.path.as_slice(),
                None => &[],
            };
            let entry = self.entry(version, previous)?;
            entries.push(entry);
        }
        let (mut cached_tree, mut shared, mut sparse) = (None, None, false);
        while self.at < self.bytes.len() {
            let signature = self.take(WORD_BYTES)?;
            let length = self.word()? as usize;
            let content = self.take(length)?;
            if signature == TREE_EXTENSION {
                if !content.is_empty() {
                    let mut reader = Reader { bytes: content, at: 0, id_bytes: self.id_bytes };
                    cached_tree = Some(reader.cached_tree()?);
                }
            } else if signature == SPLIT_EXTENSION {
                let id = Reader { bytes: content, at: 0, id_bytes: self.id_bytes }.id()?;
                shared = Some(id).filter(|id| !id.is_zero());
            } else if signature == SPARSE_EXTENSION {
                sparse = true;
            } else if !signature[0].is_ascii_uppercase() {
                return Err(damaged(UNKNOWN_EXTENSION));
            }
        }
        Ok(Content { entries, cached_tree, shared, sparse })
    }

    fn entry(&mut self, version: u32, previous: &[u8]) -> Result<Entry, Error> {
        let start = self.at;
        let ctime = (self.word()?, self.word()?);
        let mtime = (self.word()?, self.word()?);
        let (dev, ino) = (self.word()?, self.word()?);
        let mode = self.word()?;
        let (uid, gid) = (self.word()?, self.word()?);
        let size = self.word()?;
        let id = self.id()?;
        let flags = self.half_word()?;
        let extended = if flags & EXTENDED != 0 { self.half_word()? } else { 0 };
        let path = if version == COMPRESSED_VERSION {
            let dropped = self.varint()?;
            let kept = previous.len().checked_sub(dropped).ok_or_else(|| damaged(DAMAGED))?;
            [&previous[..kept], self.until(0)?].concat()
        } else {
            let path = self.until(0)?.to_vec();
            let length = self.at - 1 - start;
            self.at = start + (length / ALIGNMENT_BYTES + 1) * ALIGNMENT_BYTES;
            if self.at > self.bytes.len() {
                return Err(damaged(DAMAGED));
            }
            path
        };
        Ok(Entry {
            path,
            id,
            mode,
            stat: Stat { mtime, ctime, dev, ino, uid, gid, size },
            stage: (flags & STAGE_MASK) >> STAGE_SHIFT,
            assume_unchanged: flags & ASSUME_UNCHANGED != 0,
            skip_worktree: extended & SKIP_WORKTREE != 0,
            intent_to_add: extended & INTENT_TO_ADD != 0,
        })
    }

    fn cached_tree(&mut self) -> Result<CachedTree, Error> {
        let (mut tree, mut missing) = self.cached_directory()?;
        let mut parents = Vec::new();
        loop {
            if missing > 0 {
                if parents.len() == MAX_TREE_DEPTH {
                    return Err(too_deep());
                }
                let (child, below) = self.cached_directory()?;
                parents.push((std::mem::replace(&mut tree, child), missing - 1));
                missing = below;
                continue;
            }
            let Some((mut parent, waiting)) = parents.pop() else {
                return Ok(tree);
            };
            parent.children.push(tree);
            (tree, missing) = (parent, waiting);
        }
    }

    fn cached_directory(&mut self) -> Result<(CachedTree, usize), Error> {
        let name = self.until(0)?.to_vec();
        let entries = self.text(b' ')?;
        let children = self.text(b'\n')?.parse::<usize>().map_err(|_| damaged(DAMAGED))?;
        let valid = if entries == INVALID_CACHED_TREE {
            None
        } else {
            let entries = entries.parse::<usize>().map_err(|_| damaged(DAMAGED))?;
            Some((entries, self.id()?))
        };
        Ok((CachedTree { name, valid, children: Vec::new() }, children))
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let bytes = self
            .at
            .checked_add(count)
            .and_then(|end| self.bytes.get(self.at..end))
            .ok_or_else(|| damaged(DAMAGED))?;
        self.at += count;
        Ok(bytes)
    }

    fn word(&mut self) -> Result<u32, Error> {
        let bytes = self.take(WORD_BYTES)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn half_word(&mut self) -> Result<u16, Error> {
        let bytes = self.take(FLAG_BYTES)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn id(&mut self) -> Result<Oid, Error> {
        Oid::from_bytes(self.take(self.id_bytes)?).map_err(|_| damaged(DAMAGED))
    }

    fn until(&mut self, end: u8) -> Result<&'a [u8], Error> {
        let rest = &self.bytes[self.at..];
        let length = rest.iter().position(|byte| *byte == end).ok_or_else(|| damaged(DAMAGED))?;
        self.at += length + 1;
        Ok(&rest[..length])
    }

    fn text(&mut self, end: u8) -> Result<&'a str, Error> {
        std::str::from_utf8(self.until(end)?).map_err(|_| damaged(DAMAGED))
    }

    fn varint(&mut self) -> Result<usize, Error> {
        let mut byte = self.take(1)?[0];
        let mut value = usize::from(byte & VARINT_VALUE);
        while byte & VARINT_CONTINUES != 0 {
            byte = self.take(1)?[0];
            value = value
                .checked_add(1)
                .and_then(|value| value.checked_mul(1 << VARINT_BITS))
                .and_then(|value| value.checked_add(usize::from(byte & VARINT_VALUE)))
                .ok_or_else(|| damaged(DAMAGED))?;
        }
        Ok(value)
    }
}

pub(super) fn too_deep() -> Error {
    damaged(TOO_DEEP)
}

fn damaged(detail: &str) -> Error {
    Error::Git { operation: STATUS_INDEX_OPERATION, detail: detail.to_owned() }
}
