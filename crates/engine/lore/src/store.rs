use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};

use shared_errors::Error;

use crate::Checkpoint;
use crate::read::{self, Budget, absent, array, too_large, u32_at, u64_at, unreadable};

pub(crate) type Hash = [u8; 32];
pub(crate) type Id = [u8; 16];

const MAX_BUCKET_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FRAGMENT_BYTES: u32 = 256 * 1024;
const MAX_FRAGMENT_DEPTH: usize = 8;
const MAX_CONTENT_FRAGMENTS: u64 = 4096;
const SMALL_FRAGMENT_BYTES: u64 = 1024;
const MAX_READ_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const LOOKUP_BYTES: usize = 4096;
const BUCKET_HEADER_BYTES: usize = 16;
const PACK_DIRECTORY: &str = "pack";
const MUTABLE_ENTRY_BYTES: usize = 80;
const MUTABLE_VERSIONS: [u32; 2] = [2, 3];
const IMMUTABLE_ENTRY_BYTES: usize = 96;
const IMMUTABLE_VERSIONS: [u32; 2] = [4, 5];
const REFERENCE_BYTES: usize = 40;
const LEVEL_MAGIC: [u8; 4] = *b"LVNO";
const LEVEL_VERSION: u32 = 1;
const LEVELS: [u32; 5] = [1, 32, 64, 128, 256];
const FULL_LEVEL: u32 = 256;
const FRAGMENTED: u32 = 0b1;
const LZ4: u32 = 0b10;
const ZSTD: u32 = 0b1000;
const COMPRESSED: u32 = 0b1111_1110;
const OBLITERATION: u32 = 0b11_0000_0000;

pub(crate) struct Store<'a> {
    control: PathBuf,
    partition: Id,
    checkpoint: Checkpoint<'a>,
    reads: RefCell<Budget>,
    bucket: Cell<Option<(PathBuf, Vec<u8>)>>,
}

struct Fragment {
    flags: u32,
    size_content: u64,
    payload: Vec<u8>,
}

enum Piece<'p> {
    Bytes(&'p [u8]),
    Zeros(u64),
}

type Sink<'s> = &'s mut dyn FnMut(Piece<'_>) -> Result<(), Error>;

struct Stored {
    flags: u32,
    size_payload: u32,
    size_content: u64,
    pack_offset: u32,
    pack_file: u32,
}

fn bucket_of(base: &Path, hash: &Hash) -> Result<(PathBuf, PathBuf), Error> {
    let group = base.join("index").join(format!("{:02x}", hash[0]));
    let count = match read::file(&group.join("level"), BUCKET_HEADER_BYTES as u64)? {
        None => FULL_LEVEL,
        Some(marker) => {
            let count = u32_at(&marker, 8)?;
            let known = array(&marker, 0)? == LEVEL_MAGIC
                && u32_at(&marker, 4)? == LEVEL_VERSION
                && LEVELS.contains(&count);
            if !known {
                return Err(unreadable("unknown store level marker"));
            }
            count
        }
    };
    let index = match count {
        1 => 0,
        _ => u32::from(hash[1]) >> (FULL_LEVEL / count).trailing_zeros(),
    };
    let bucket = group.join(format!("index_{index:02x}"));
    Ok((group, bucket))
}

fn entries(bucket: &[u8], versions: [u32; 2], size: usize) -> Result<&[u8], Error> {
    let version = u32_at(bucket, 0)?;
    if !versions.contains(&version) {
        return Err(unreadable(format!("unknown store version {version}")));
    }
    let count = u32_at(bucket, 8)? as usize;
    let start = count.checked_mul(4).and_then(|index| index.checked_add(BUCKET_HEADER_BYTES));
    let end =
        count.checked_mul(size).zip(start).and_then(|(length, start)| start.checked_add(length));
    start
        .zip(end)
        .and_then(|(start, end)| bucket.get(start..end))
        .ok_or_else(|| unreadable("a store bucket ends early"))
}

fn all_reads() -> Budget {
    Budget::new(MAX_READ_BYTES, "too much of the local store has to be read")
}

impl<'a> Store<'a> {
    pub(crate) fn new(control: PathBuf, partition: Id, checkpoint: Checkpoint<'a>) -> Self {
        let reads = RefCell::new(all_reads());
        Self { control, partition, checkpoint, reads, bucket: Cell::default() }
    }

    pub(crate) fn allow_all_reads_again(&self) {
        *self.reads.borrow_mut() = all_reads();
    }

    fn spend(&self, bytes: usize) -> Result<(), Error> {
        (self.checkpoint)()?;
        self.reads.borrow_mut().take(bytes)
    }

    pub(crate) fn value(&self, key: &Hash) -> Result<Option<Hash>, Error> {
        let (_, path) = bucket_of(&self.control.join("mutable"), key)?;
        let Some(bucket) = read::file(&path, MAX_BUCKET_BYTES)? else {
            return Ok(None);
        };
        for entry in entries(&bucket, MUTABLE_VERSIONS, MUTABLE_ENTRY_BYTES)?
            .as_chunks::<MUTABLE_ENTRY_BYTES>()
            .0
        {
            if array(entry, 0)? == self.partition && array(entry, 16)? == *key {
                return array(entry, 48).map(Some);
            }
        }
        Ok(None)
    }

    fn find(&self, bucket: &[u8], hash: &Hash) -> Result<Option<Stored>, Error> {
        for entry in entries(bucket, IMMUTABLE_VERSIONS, IMMUTABLE_ENTRY_BYTES)?
            .as_chunks::<IMMUTABLE_ENTRY_BYTES>()
            .0
        {
            if array(entry, 0)? != *hash || array(entry, 48)? != self.partition {
                continue;
            }
            let stored = Stored {
                flags: u32_at(entry, 64)?,
                size_payload: u32_at(entry, 68)?,
                size_content: u64_at(entry, 72)?,
                pack_offset: u32_at(entry, 80)?,
                pack_file: u32_at(entry, 84)?,
            };
            if stored.pack_file != 0 && stored.flags & OBLITERATION == 0 {
                return Ok(Some(stored));
            }
        }
        Ok(None)
    }

    fn stored(&self, path: PathBuf, hash: &Hash) -> Result<Option<Stored>, Error> {
        self.spend(LOOKUP_BYTES)?;
        let bucket = match self.bucket.take().filter(|(held, _)| *held == path) {
            Some((_, bucket)) => bucket,
            None => match read::file(&path, MAX_BUCKET_BYTES)? {
                Some(bucket) => bucket,
                None => return Ok(None),
            },
        };
        self.spend(bucket.len())?;
        let found = self.find(&bucket, hash);
        self.bucket.set(Some((path, bucket)));
        found
    }

    fn fragment(&self, hash: &Hash) -> Result<Fragment, Error> {
        let missing = || absent("a fragment is not in the local store");
        let (group, path) = bucket_of(&self.control.join("immutable"), hash)?;
        let stored = self.stored(path, hash)?.ok_or_else(missing)?;
        if stored.size_payload > MAX_FRAGMENT_BYTES {
            return Err(unreadable("a fragment is larger than the format allows"));
        }
        let payload = read::range(
            &group.join(PACK_DIRECTORY).join(stored.pack_file.to_string()),
            u64::from(stored.pack_offset),
            stored.size_payload as usize,
        )?;
        let payload = decompressed(&stored, payload)?;
        self.spend(payload.len())?;
        if blake3::hash(&payload).as_bytes() != hash {
            return Err(unreadable("a fragment does not match its hash"));
        }
        Ok(Fragment { flags: stored.flags, size_content: stored.size_content, payload })
    }

    pub(crate) fn content(&self, hash: &Hash, limit: u64) -> Result<Vec<u8>, Error> {
        let mut content = Vec::new();
        let mut fragments =
            Budget::new(MAX_CONTENT_FRAGMENTS, "content is cut into too many fragments");
        self.pieces(hash, limit, &mut fragments, &mut |piece| {
            match piece {
                Piece::Bytes(bytes) => content.extend_from_slice(bytes),
                Piece::Zeros(count) => {
                    let end = content.len() as u64 + count;
                    let end = usize::try_from(end).map_err(|_| too_large("content is too long"))?;
                    content.resize(end, 0);
                }
            }
            Ok(())
        })?;
        Ok(content)
    }

    pub(crate) fn holds(&self, hash: &Hash, path: &Path, length: u64) -> Result<bool, Error> {
        if *hash == Hash::default() {
            return Ok(length == 0);
        }
        if self.fragment(hash)?.size_content != length {
            return Ok(false);
        }
        let mut file = read::Compared::open(path)?;
        let most = MAX_CONTENT_FRAGMENTS + length / SMALL_FRAGMENT_BYTES;
        let mut fragments = Budget::new(most, "content is cut into too many fragments");
        self.pieces(hash, length, &mut fragments, &mut |piece| match piece {
            Piece::Bytes(bytes) => file.compare(bytes),
            Piece::Zeros(count) => file.compare_zeros(count),
        })?;
        Ok(file.same())
    }

    fn pieces(
        &self,
        hash: &Hash,
        limit: u64,
        fragments: &mut Budget,
        sink: Sink<'_>,
    ) -> Result<(), Error> {
        if *hash == Hash::default() {
            return Ok(());
        }
        let fragment = self.fragment(hash)?;
        if fragment.size_content > limit {
            return Err(too_large(format!("content has {} bytes", fragment.size_content)));
        }
        self.spend(fragment.size_content as usize)?;
        if fragment.flags & FRAGMENTED != 0 {
            return self.assemble(&fragment, 0, fragments, &mut 0, sink);
        }
        if fragment.payload.len() as u64 != fragment.size_content {
            return Err(unreadable("a fragment has the wrong size"));
        }
        sink(Piece::Bytes(&fragment.payload))
    }

    fn assemble(
        &self,
        list: &Fragment,
        depth: usize,
        fragments: &mut Budget,
        at: &mut u64,
        sink: Sink<'_>,
    ) -> Result<(), Error> {
        let broken = || unreadable("a fragment list is broken");
        if depth > MAX_FRAGMENT_DEPTH
            || list.payload.is_empty()
            || !list.payload.len().is_multiple_of(REFERENCE_BYTES)
        {
            return Err(broken());
        }
        fragments.take(list.payload.len() / REFERENCE_BYTES)?;
        let level_end = at.checked_add(list.size_content).ok_or_else(broken)?;
        let mut references = list.payload.as_chunks::<REFERENCE_BYTES>().0.iter().peekable();
        while let Some(reference) = references.next() {
            let hash: Hash = array(reference, 0)?;
            let start = u64_at(reference, 32)?;
            let end = match references.peek() {
                Some(next) => u64_at(*next, 32)?,
                None => level_end,
            };
            if start != *at || end <= start || end > level_end {
                return Err(broken());
            }
            if hash == Hash::default() {
                sink(Piece::Zeros(end - start))?;
                *at = end;
                continue;
            }
            let part = self.fragment(&hash)?;
            if part.size_content != end - start {
                return Err(broken());
            }
            if part.flags & FRAGMENTED != 0 {
                self.assemble(&part, depth + 1, fragments, at, sink)?;
            } else if part.payload.len() as u64 == part.size_content {
                sink(Piece::Bytes(&part.payload))?;
                *at = end;
            } else {
                return Err(broken());
            }
        }
        Ok(())
    }
}

fn decompressed(stored: &Stored, payload: Vec<u8>) -> Result<Vec<u8>, Error> {
    let compression = stored.flags & COMPRESSED;
    if compression == 0 {
        return Ok(payload);
    }
    if stored.flags & FRAGMENTED != 0 || stored.size_content > u64::from(MAX_FRAGMENT_BYTES) {
        return Err(unreadable("a compressed fragment has impossible sizes"));
    }
    let size = stored.size_content as usize;
    let content = match compression {
        LZ4 => lz4_flex::block::decompress(&payload, size)
            .map_err(|error| unreadable(error.to_string()))?,
        ZSTD => {
            let decoder = ruzstd::decoding::StreamingDecoder::new(payload.as_slice())
                .map_err(|error| unreadable(error.to_string()))?;
            let mut content = Vec::with_capacity(size);
            decoder
                .take(stored.size_content + 1)
                .read_to_end(&mut content)
                .map_err(|error| unreadable(error.to_string()))?;
            content
        }
        other => return Err(unreadable(format!("unsupported compression {other:#x}"))),
    };
    if content.len() != size {
        return Err(unreadable("a compressed fragment has the wrong size"));
    }
    Ok(content)
}
