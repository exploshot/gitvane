use std::{fmt::Debug, marker::PhantomData};

use serde::{Serialize, de::DeserializeOwned};
use shared_errors::Error;

use super::table::ENGINE_SUBJECT;
use crate::error::{store_err, store_failure};

const TEXT_ESCAPE: u8 = 0x00;
const TEXT_ESCAPED_ZERO: u8 = 0xFF;
const TEXT_TERMINATOR_TAIL: u8 = 0x01;
const TEXT_TERMINATOR: [u8; 2] = [TEXT_ESCAPE, TEXT_TERMINATOR_TAIL];
pub(super) const RECORD_VERSION_BYTES: usize = size_of::<u64>();
const KEY_DECODE_OPERATION: &str = "decode_key";
const KEY_UNKNOWN_ESCAPE: &str = "key contains an unknown escape sequence";
const KEY_TRUNCATED_ESCAPE: &str = "key ends inside an escape sequence";
const KEY_UNTERMINATED_TEXT: &str = "key ends inside an unterminated text segment";
const KEY_NOT_SINGLE_TEXT: &str = "key does not hold exactly one text segment";
pub const MAX_RECORD_BYTES: usize = 64 * 1024 * 1024;

fn key_decode_failure(detail: &str) -> Error {
    store_failure(KEY_DECODE_OPERATION, ENGINE_SUBJECT, detail)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum DurabilityClass {
    #[default]
    Relaxed,
    Synced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyspacePrefix {
    pub name: &'static str,
    pub bytes: &'static [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefixCollision {
    pub first: &'static str,
    pub second: &'static str,
}

pub fn prefix_collisions(prefixes: &[KeyspacePrefix]) -> Vec<PrefixCollision> {
    prefixes
        .iter()
        .enumerate()
        .flat_map(|(index, first)| {
            prefixes
                .iter()
                .skip(index + 1)
                .filter(|second| overlaps(first, second))
                .map(|second| PrefixCollision { first: first.name, second: second.name })
        })
        .collect()
}

fn overlaps(first: &KeyspacePrefix, second: &KeyspacePrefix) -> bool {
    first.name == second.name
        || first.bytes.starts_with(second.bytes)
        || second.bytes.starts_with(first.bytes)
}

#[derive(Clone, Copy)]
pub struct KeyspaceDescriptor {
    pub prefix: KeyspacePrefix,
    pub value_format: u8,
    pub durability: DurabilityClass,
    render_payload: fn(&[u8]) -> Result<String, Error>,
}

impl KeyspaceDescriptor {
    pub(super) fn render(&self, stored: &[u8]) -> Result<String, Error> {
        let (_, value) = split_record(stored, self.prefix.name)?;
        let (format, payload) = value.split_first().ok_or_else(|| {
            store_failure("decode", self.prefix.name, "value format byte missing")
        })?;
        if *format != self.value_format {
            return Err(Error::Migration {
                version_found: u32::from(*format),
                version_expected: u32::from(self.value_format),
            });
        }
        (self.render_payload)(payload)
    }
}

fn render_payload<V: DeserializeOwned + Debug>(payload: &[u8]) -> Result<String, Error> {
    let value: V = postcard::from_bytes(payload).map_err(store_err("decode", ENGINE_SUBJECT))?;
    Ok(format!("{value:?}"))
}

pub struct Keyspace<V> {
    prefix: KeyspacePrefix,
    value_format: u8,
    durability: DurabilityClass,
    value: PhantomData<fn() -> V>,
}

impl<V> Keyspace<V> {
    pub(super) const fn new(
        name: &'static str,
        bytes: &'static [u8],
        value_format: u8,
        durability: DurabilityClass,
    ) -> Self {
        Self {
            prefix: KeyspacePrefix { name, bytes },
            value_format,
            durability,
            value: PhantomData,
        }
    }

    pub const fn prefix(&self) -> KeyspacePrefix {
        self.prefix
    }

    pub const fn name(&self) -> &'static str {
        self.prefix.name
    }

    pub const fn durability(&self) -> DurabilityClass {
        self.durability
    }

    pub(super) fn physical_key(&self, key: &RecordKey) -> Vec<u8> {
        [self.prefix.bytes, key.as_bytes()].concat()
    }
}

impl<V: DeserializeOwned + Debug> Keyspace<V> {
    pub fn descriptor(&self) -> KeyspaceDescriptor {
        KeyspaceDescriptor {
            prefix: self.prefix,
            value_format: self.value_format,
            durability: self.durability,
            render_payload: render_payload::<V>,
        }
    }
}

impl<V: Serialize> Keyspace<V> {
    pub(super) fn encode_value(&self, value: &V) -> Result<Vec<u8>, Error> {
        let payload = postcard::to_allocvec(value).map_err(store_err("encode", self.name()))?;
        Ok([&[self.value_format], payload.as_slice()].concat())
    }
}

impl<V: DeserializeOwned> Keyspace<V> {
    pub(super) fn decode_record(&self, stored: &[u8]) -> Result<Record<V>, Error> {
        self.decode_projection(stored)
    }
}

impl<V> Keyspace<V> {
    pub(super) fn decode_projection<P: DeserializeOwned>(
        &self,
        stored: &[u8],
    ) -> Result<Record<P>, Error> {
        let (version, value) = split_record(stored, self.name())?;
        let (format, payload) = value
            .split_first()
            .ok_or_else(|| store_failure("decode", self.name(), "value format byte missing"))?;
        if *format != self.value_format {
            return Err(Error::Migration {
                version_found: u32::from(*format),
                version_expected: u32::from(self.value_format),
            });
        }
        let value = postcard::from_bytes(payload).map_err(store_err("decode", self.name()))?;
        Ok(Record { version, value })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordVersion(u64);

impl RecordVersion {
    pub const ABSENT: Self = Self(0);

    pub const fn get(self) -> u64 {
        self.0
    }

    pub(super) fn successor(self) -> Result<Self, Error> {
        self.0
            .checked_add(1)
            .map(Self)
            .ok_or_else(|| store_failure("commit_counter", ENGINE_SUBJECT, "counter exhausted"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record<V> {
    pub version: RecordVersion,
    pub value: V,
}

pub(super) fn stored_record(version: RecordVersion, value: &[u8]) -> Vec<u8> {
    [version.0.to_be_bytes().as_slice(), value].concat()
}

pub(super) fn split_record<'a>(
    stored: &'a [u8],
    keyspace: &str,
) -> Result<(RecordVersion, &'a [u8]), Error> {
    let (version, value) = stored
        .split_first_chunk::<RECORD_VERSION_BYTES>()
        .ok_or_else(|| store_failure("decode", keyspace, "record version missing"))?;
    Ok((RecordVersion(u64::from_be_bytes(*version)), value))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordKey(Vec<u8>);

impl RecordKey {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn u32(mut self, value: u32) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub fn u64(mut self, value: u64) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub fn i64(mut self, value: i64) -> Self {
        self.0.extend_from_slice(&(value.cast_unsigned() ^ (1 << (u64::BITS - 1))).to_be_bytes());
        self
    }

    pub fn fixed<const BYTES: usize>(mut self, value: &[u8; BYTES]) -> Self {
        self.0.extend_from_slice(value);
        self
    }

    pub fn text(mut self, value: &str) -> Self {
        for byte in value.bytes() {
            match byte {
                TEXT_ESCAPE => self.0.extend_from_slice(&[TEXT_ESCAPE, TEXT_ESCAPED_ZERO]),
                other => self.0.push(other),
            }
        }
        self.0.extend_from_slice(&TEXT_TERMINATOR);
        self
    }

    pub fn texts(&self) -> Result<Vec<String>, Error> {
        let mut texts = Vec::new();
        let mut current = Vec::new();
        let mut remaining = self.0.iter().copied();
        while let Some(byte) = remaining.next() {
            if byte != TEXT_ESCAPE {
                current.push(byte);
                continue;
            }
            match remaining.next() {
                Some(TEXT_ESCAPED_ZERO) => current.push(TEXT_ESCAPE),
                Some(TEXT_TERMINATOR_TAIL) => texts.push(
                    String::from_utf8(std::mem::take(&mut current))
                        .map_err(|error| key_decode_failure(&error.to_string()))?,
                ),
                Some(_) => return Err(key_decode_failure(KEY_UNKNOWN_ESCAPE)),
                None => return Err(key_decode_failure(KEY_TRUNCATED_ESCAPE)),
            }
        }
        if current.is_empty() { Ok(texts) } else { Err(key_decode_failure(KEY_UNTERMINATED_TEXT)) }
    }

    pub fn single_text(&self) -> Result<String, Error> {
        let mut texts = self.texts()?;
        match (texts.pop(), texts.is_empty()) {
            (Some(text), true) => Ok(text),
            _ => Err(key_decode_failure(KEY_NOT_SINGLE_TEXT)),
        }
    }

    pub fn trailing_u64(&self) -> Option<u64> {
        let (_, tail) = self.0.split_last_chunk::<{ size_of::<u64>() }>()?;
        Some(u64::from_be_bytes(*tail))
    }

    pub fn trailing_i64(&self) -> Option<i64> {
        self.trailing_u64().map(|raw| (raw ^ (1 << (u64::BITS - 1))).cast_signed())
    }

    pub fn from_encoded(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}
