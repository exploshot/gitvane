use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

use shared_errors::{Error, LoreRefusal};

const ZERO_PART_BYTES: u64 = 64 * 1024;

pub(crate) fn refused(refusal: LoreRefusal, detail: impl Into<String>) -> Error {
    Error::Lore { refusal, detail: detail.into() }
}

pub(crate) fn unreadable(detail: impl Into<String>) -> Error {
    refused(LoreRefusal::Unreadable, detail)
}

pub(crate) fn absent(detail: impl Into<String>) -> Error {
    refused(LoreRefusal::NotOnThisComputer, detail)
}

pub(crate) fn too_large(detail: impl Into<String>) -> Error {
    refused(LoreRefusal::TooLarge, detail)
}

pub(crate) struct Budget {
    left: u64,
    refusal: &'static str,
}

impl Budget {
    pub(crate) fn new(limit: u64, refusal: &'static str) -> Self {
        Self { left: limit, refusal }
    }

    pub(crate) fn take(&mut self, amount: usize) -> Result<(), Error> {
        let Some(left) = self.left.checked_sub(amount as u64) else {
            self.left = 0;
            return Err(too_large(self.refusal));
        };
        self.left = left;
        Ok(())
    }
}

pub(crate) fn array<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], Error> {
    bytes
        .get(at..)
        .and_then(<[u8]>::first_chunk::<N>)
        .copied()
        .ok_or_else(|| unreadable("a record ends early"))
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> Result<u16, Error> {
    array(bytes, at).map(u16::from_le_bytes)
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> Result<u32, Error> {
    array(bytes, at).map(u32::from_le_bytes)
}

pub(crate) fn u64_at(bytes: &[u8], at: usize) -> Result<u64, Error> {
    array(bytes, at).map(u64::from_le_bytes)
}

fn open(path: &Path) -> Result<Option<(File, u64)>, Error> {
    let failed = |error: std::io::Error| unreadable(format!("{}: {error}", path.display()));
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    if !metadata.is_file() {
        return Err(unreadable(format!("{} is not a file", path.display())));
    }
    let file = File::open(path).map_err(failed)?;
    Ok(Some((file, metadata.len())))
}

pub(crate) struct Compared<'a> {
    path: &'a Path,
    file: File,
    buffer: Vec<u8>,
    same: bool,
}

impl<'a> Compared<'a> {
    pub(crate) fn open(path: &'a Path) -> Result<Self, Error> {
        let Some((file, _)) = open(path)? else {
            return Err(absent(format!("{} is missing", path.display())));
        };
        Ok(Self { path, file, buffer: Vec::new(), same: true })
    }

    pub(crate) fn same(&self) -> bool {
        self.same
    }

    pub(crate) fn compare(&mut self, expected: &[u8]) -> Result<(), Error> {
        if self.next(expected.len())? {
            self.same = self.buffer == expected;
        }
        Ok(())
    }

    pub(crate) fn compare_zeros(&mut self, mut count: u64) -> Result<(), Error> {
        while count > 0 && self.same {
            let part = count.min(ZERO_PART_BYTES);
            if self.next(part as usize)? {
                self.same = self.buffer.iter().all(|byte| *byte == 0);
            }
            count -= part;
        }
        Ok(())
    }

    fn next(&mut self, length: usize) -> Result<bool, Error> {
        if !self.same {
            return Ok(false);
        }
        self.buffer.resize(length, 0);
        match self.file.read_exact(&mut self.buffer) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => self.same = false,
            Err(error) => return Err(unreadable(format!("{}: {error}", self.path.display()))),
        }
        Ok(self.same)
    }
}

pub(crate) fn file(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, Error> {
    let Some((file, length)) = open(path)? else {
        return Ok(None);
    };
    if length > limit {
        return Err(too_large(format!("{} has {length} bytes", path.display())));
    }
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| unreadable(format!("{}: {error}", path.display())))?;
    Ok(Some(bytes))
}

pub(crate) fn range(path: &Path, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
    let Some((mut file, _)) = open(path)? else {
        return Err(absent(format!("{} is missing", path.display())));
    };
    let mut bytes = vec![0; length];
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.read_exact(&mut bytes))
        .map_err(|error| unreadable(format!("{}: {error}", path.display())))?;
    Ok(bytes)
}
