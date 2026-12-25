use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use git2::{ObjectFormat, Oid};
use shared_errors::Error;

use super::{STATUS_INDEX_OPERATION, file_error};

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
const INVALID_CACHED_TREE: &str = "-1";
const DAMAGED: &str = "the index file is damaged";
const UNSORTED: &str = "the index file is damaged: its entries are not in order";
const TOO_DEEP: &str = "directories are nested too deep";
pub(super) const MAX_TREE_DEPTH: usize = 2048;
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

impl IndexFile {
    pub(super) fn read(path: &Path, format: ObjectFormat) -> Result<Self, Error> {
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
        let (entries, cached_tree) = Reader { bytes: body, at: 0, id_bytes }.index()?;
        Ok(Self { entries, cached_tree, written })
    }

    pub(super) fn is_racy(&self, stat: &Stat) -> bool {
        self.written <= stat.mtime
    }

    pub(super) fn under(&self, within: Range<usize>, prefix: &[u8]) -> Range<usize> {
        let entries = &self.entries[within.clone()];
        let start = entries.partition_point(|entry| entry.path.as_slice() < prefix);
        let length = entries[start..].partition_point(|entry| entry.path.starts_with(prefix));
        within.start + start..within.start + start + length
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    id_bytes: usize,
}

impl<'a> Reader<'a> {
    fn index(&mut self) -> Result<(Vec<Entry>, Option<CachedTree>), Error> {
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
            let ascends = match entries.last() {
                Some(last) => (&last.path, last.stage) < (&entry.path, entry.stage),
                None => !entry.path.is_empty(),
            };
            if !ascends {
                return Err(damaged(UNSORTED));
            }
            entries.push(entry);
        }
        let mut cached_tree = None;
        while self.at < self.bytes.len() {
            let signature = self.take(WORD_BYTES)?;
            let length = self.word()? as usize;
            let content = self.take(length)?;
            if signature == TREE_EXTENSION {
                if !content.is_empty() {
                    let mut reader = Reader { bytes: content, at: 0, id_bytes: self.id_bytes };
                    cached_tree = Some(reader.cached_tree()?);
                }
            } else if !signature[0].is_ascii_uppercase() {
                return Err(Error::IndexExtensionUnsupported {
                    extension: String::from_utf8_lossy(signature).into_owned(),
                });
            }
        }
        Ok((entries, cached_tree))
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
