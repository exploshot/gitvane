use shared_errors::{Error, RelaySpaceError, Result};
use zeroize::Zeroizing;

pub(crate) fn refuse(reason: RelaySpaceError) -> Error {
    Error::RelaySpace { reason }
}

pub(crate) fn malformed() -> Error {
    refuse(RelaySpaceError::Malformed)
}

pub(crate) struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    pub(crate) fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.rest.split_at_checked(length).ok_or_else(malformed)?;
        self.rest = tail;
        Ok(head)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (head, tail) = self.rest.split_first_chunk::<N>().ok_or_else(malformed)?;
        self.rest = tail;
        Ok(*head)
    }

    pub(crate) fn byte(&mut self) -> Result<u8> {
        self.array::<1>().map(|[byte]| byte)
    }

    pub(crate) fn u16(&mut self) -> Result<u16> {
        self.array().map(u16::from_be_bytes)
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_be_bytes)
    }

    pub(crate) fn u64(&mut self) -> Result<u64> {
        self.array().map(u64::from_be_bytes)
    }

    pub(crate) fn text(&mut self, length: usize, limit: usize) -> Result<&'a str> {
        if length > limit {
            return Err(refuse(RelaySpaceError::TooLarge));
        }
        std::str::from_utf8(self.take(length)?).map_err(|_| malformed())
    }

    pub(crate) fn rest(self) -> &'a [u8] {
        self.rest
    }

    pub(crate) fn finish(self) -> Result<()> {
        if self.rest.is_empty() { Ok(()) } else { Err(malformed()) }
    }
}

pub(crate) fn push_short(out: &mut Vec<u8>, text: &str) -> Result<()> {
    out.push(u8::try_from(text.len()).map_err(|_| refuse(RelaySpaceError::TooLarge))?);
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

pub(crate) fn push_long(out: &mut Vec<u8>, text: &str) -> Result<()> {
    let length = u16::try_from(text.len()).map_err(|_| refuse(RelaySpaceError::TooLarge))?;
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

pub(crate) fn push_hex(out: &mut String, bytes: &[u8]) {
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            out.extend(char::from_digit(u32::from(nibble), 16));
        }
    }
}

pub(crate) fn from_hex(text: &str) -> Result<Zeroizing<Vec<u8>>> {
    if !text.len().is_multiple_of(2) {
        return Err(malformed());
    }
    let digit = |symbol: u8| char::from(symbol).to_digit(16).ok_or_else(malformed);
    let mut out = Zeroizing::new(Vec::with_capacity(text.len() / 2));
    for pair in text.as_bytes().chunks_exact(2) {
        let [high, low] = pair else { return Err(malformed()) };
        let value = digit(*high)? << 4 | digit(*low)?;
        out.push(u8::try_from(value).map_err(|_| malformed())?);
    }
    Ok(out)
}
