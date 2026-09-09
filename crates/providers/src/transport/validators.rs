use std::sync::{Mutex, MutexGuard};

use reqwest::{
    header::{HeaderMap, HeaderValue, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED},
    Method, StatusCode, Url,
};
use shared_errors::{Error, Result};

use crate::{contract::identity::AccountScope, transport::bounded::BoundedFifoMap};

pub const MAX_VALIDATOR_BYTES: usize = 256;
pub const MAX_CACHED_VALIDATORS: usize = 512;
pub const MAX_REQUEST_KEY_BYTES: usize = 9_216;

const KEY_SEPARATOR: char = '\u{1f}';
const WILDCARD_VALIDATOR: &[u8] = b"*";
const PRINTABLE_MIN: u8 = 0x20;
const PRINTABLE_MAX: u8 = 0x7e;
const OVERSIZED_KEY: &str = "provider request identity exceeds its size limit";
const OVERSIZED_CACHE: &str = "provider validator cache exceeds its entry ceiling";
const UNUSABLE_VALIDATOR: &str = "provider validator cannot be sent as a request header";
const POISONED_CACHE: &str = "provider validator cache is unavailable";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequestKey(String);

impl RequestKey {
    pub fn new(scope: &AccountScope, method: &Method, url: &Url) -> Result<Self> {
        let key = format!(
            "{}{KEY_SEPARATOR}{}{KEY_SEPARATOR}{}",
            scope.id(),
            method.as_str(),
            url.as_str()
        );
        if key.len() > MAX_REQUEST_KEY_BYTES {
            return Err(Error::Validation { reason: OVERSIZED_KEY.to_owned() });
        }
        Ok(Self(key))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validators {
    etag: Option<String>,
    last_modified: Option<String>,
}

impl Validators {
    pub fn from_headers(headers: &HeaderMap) -> Option<Self> {
        let etag = accepted(headers, ETAG.as_str());
        let last_modified = accepted(headers, LAST_MODIFIED.as_str());
        if etag.is_none() && last_modified.is_none() {
            return None;
        }
        Some(Self { etag, last_modified })
    }

    pub fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    pub fn last_modified(&self) -> Option<&str> {
        self.last_modified.as_deref()
    }

    pub fn apply(&self, headers: &mut HeaderMap) -> Result<()> {
        if let Some(etag) = &self.etag {
            headers.insert(IF_NONE_MATCH, header_value(etag)?);
        }
        if let Some(last_modified) = &self.last_modified {
            headers.insert(IF_MODIFIED_SINCE, header_value(last_modified)?);
        }
        Ok(())
    }
}

fn header_value(raw: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(raw)
        .map_err(|_| Error::Validation { reason: UNUSABLE_VALIDATOR.to_owned() })
}

fn accepted(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(name)?.as_bytes().trim_ascii();
    let usable = !raw.is_empty()
        && raw.len() <= MAX_VALIDATOR_BYTES
        && raw != WILDCARD_VALIDATOR
        && raw.iter().all(|byte| (PRINTABLE_MIN..=PRINTABLE_MAX).contains(byte));
    usable.then(|| raw.iter().map(|byte| char::from(*byte)).collect())
}

pub struct ValidatorCache {
    entries: Mutex<BoundedFifoMap<Validators>>,
}

impl ValidatorCache {
    pub fn new() -> Result<Self> {
        Self::with_capacity(MAX_CACHED_VALIDATORS)
    }

    pub fn with_capacity(capacity: usize) -> Result<Self> {
        if capacity > MAX_CACHED_VALIDATORS {
            return Err(Error::Validation { reason: OVERSIZED_CACHE.to_owned() });
        }
        Ok(Self { entries: Mutex::new(BoundedFifoMap::new(capacity)?) })
    }

    fn locked(&self) -> Result<MutexGuard<'_, BoundedFifoMap<Validators>>> {
        self.entries.lock().map_err(|_| Error::Validation { reason: POISONED_CACHE.to_owned() })
    }

    pub fn lookup(&self, key: &RequestKey) -> Result<Option<Validators>> {
        Ok(self.locked()?.get(key.as_str()).cloned())
    }

    pub fn remember(
        &self,
        key: &RequestKey,
        status: StatusCode,
        headers: &HeaderMap,
    ) -> Result<bool> {
        let supplied = Validators::from_headers(headers);
        let mut entries = self.locked()?;
        if status == StatusCode::NOT_MODIFIED {
            return match supplied {
                Some(validators) => {
                    entries.insert(key.as_str(), validators);
                    Ok(true)
                }
                None => Ok(entries.contains(key.as_str())),
            };
        }
        if !status.is_success() {
            entries.remove(key.as_str());
            return Ok(false);
        }
        match supplied {
            Some(validators) => {
                entries.insert(key.as_str(), validators);
                Ok(true)
            }
            None => {
                entries.remove(key.as_str());
                Ok(false)
            }
        }
    }

    pub fn forget(&self, key: &RequestKey) -> Result<()> {
        self.locked()?.remove(key.as_str());
        Ok(())
    }

    pub fn len(&self) -> Result<usize> {
        Ok(self.locked()?.len())
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.locked()?.is_empty())
    }

    pub fn capacity(&self) -> Result<usize> {
        Ok(self.locked()?.capacity())
    }
}
