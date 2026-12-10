use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use reqwest::{
    Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::Value;
use shared_errors::Result;
use shared_types::pull_request_inbox::{
    ConditionalValidatorRecord, MAX_CONDITIONAL_REQUEST_KEY_BYTES, MAX_CONDITIONAL_VALIDATORS,
};

use crate::contract::inbox::InboxSignal;
use crate::transport::{
    bounded::BoundedFifoMap,
    headers::{
        IF_MODIFIED_SINCE_HEADER, IF_NONE_MATCH_HEADER, ValidatorReading, is_valid_etag,
        is_valid_last_modified, read_etag, read_last_modified,
    },
    pagination::RateLimit,
};
use crate::wire::invalid;

pub const MAX_CACHED_VALIDATORS: usize = MAX_CONDITIONAL_VALIDATORS;

const POISONED_VALIDATOR_CACHE: &str = "the conditional validator cache lock is poisoned";
const INVALID_REQUEST_KEY: &str = "conditional request key is outside its bound";
const FOREIGN_VALIDATOR_RECORD: &str =
    "a conditional validator record belongs to another provider account";
const MALFORMED_SEEDED_VALIDATOR: &str = "a seeded conditional validator is malformed";
const MALFORMED_CALLER_VALIDATOR: &str = "a caller conditional validator is malformed";
const MALFORMED_RESPONSE_VALIDATOR: &str = "the provider returned a malformed entity tag";
const UNENCODABLE_VALIDATOR: &str = "a cached conditional validator cannot be sent as a header";
const FINGERPRINT_QUOTE: char = '"';

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequestKey(String);

impl RequestKey {
    pub fn for_url(url: &Url) -> Result<Self> {
        let mut pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        pairs.sort();
        let mut canonical = url.clone();
        canonical.set_fragment(None);
        canonical.set_query(None);
        if !pairs.is_empty() {
            canonical.query_pairs_mut().extend_pairs(pairs);
        }
        let key = canonical.as_str();
        let acceptable = !key.is_empty()
            && key.len() <= MAX_CONDITIONAL_REQUEST_KEY_BYTES
            && key.bytes().all(|byte| byte.is_ascii_graphic());
        if !acceptable {
            return Err(invalid(INVALID_REQUEST_KEY));
        }
        Ok(Self(key.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedValidator {
    etag: Option<String>,
    last_modified: Option<String>,
    stored_at: i64,
}

impl CachedValidator {
    pub fn from_headers(headers: &HeaderMap, stored_at: i64) -> Option<Self> {
        let etag = match read_etag(headers) {
            ValidatorReading::Valid(value) => Some(value),
            ValidatorReading::Absent | ValidatorReading::Malformed => None,
        };
        let last_modified = match read_last_modified(headers) {
            ValidatorReading::Valid(value) => Some(value),
            ValidatorReading::Absent | ValidatorReading::Malformed => None,
        };
        if etag.is_none() && last_modified.is_none() {
            return None;
        }
        Some(Self { etag, last_modified, stored_at })
    }

    pub fn from_etag(etag: &str) -> Result<Self> {
        if !is_valid_etag(etag.as_bytes()) {
            return Err(invalid(MALFORMED_CALLER_VALIDATOR));
        }
        Ok(Self { etag: Some(etag.to_owned()), last_modified: None, stored_at: 0 })
    }

    pub fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    pub fn last_modified(&self) -> Option<&str> {
        self.last_modified.as_deref()
    }

    pub fn request_headers(&self) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        if let Some(etag) = &self.etag {
            headers.insert(HeaderName::from_static(IF_NONE_MATCH_HEADER), encoded(etag)?);
        }
        if let Some(last_modified) = &self.last_modified {
            headers
                .insert(HeaderName::from_static(IF_MODIFIED_SINCE_HEADER), encoded(last_modified)?);
        }
        Ok(headers)
    }

    fn same_validator(&self, other: &Self) -> bool {
        self.etag == other.etag && self.last_modified == other.last_modified
    }

    fn record(&self, account_scope: &str, key: &str) -> Result<ConditionalValidatorRecord> {
        ConditionalValidatorRecord::new(
            account_scope.to_owned(),
            key.to_owned(),
            self.etag.clone(),
            self.last_modified.clone(),
            self.stored_at,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatorSlot {
    account_scope: String,
    request_key: String,
}

impl ValidatorSlot {
    pub fn account_scope(&self) -> &str {
        &self.account_scope
    }

    pub fn request_key(&self) -> &str {
        &self.request_key
    }
}

// see NGG-336: pending until the caller commits it after a complete sweep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidatorCapture {
    Stored(Box<ConditionalValidatorRecord>),
    Absent(ValidatorSlot),
    Rejected(ValidatorSlot),
}

impl ValidatorCapture {
    pub fn stored(&self) -> Option<&ConditionalValidatorRecord> {
        match self {
            Self::Stored(record) => Some(record.as_ref()),
            Self::Absent(_) | Self::Rejected(_) => None,
        }
    }

    pub fn account_scope(&self) -> &str {
        match self {
            Self::Stored(record) => record.account_scope(),
            Self::Absent(slot) | Self::Rejected(slot) => slot.account_scope(),
        }
    }

    pub fn request_key(&self) -> &str {
        match self {
            Self::Stored(record) => record.request_key(),
            Self::Absent(slot) | Self::Rejected(slot) => slot.request_key(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConditionalOutcome {
    NotModified {
        poll_interval: Option<Duration>,
    },
    Modified {
        value: Value,
        poll_interval: Option<Duration>,
        rate_limit: RateLimit,
        validator: ValidatorCapture,
    },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionalFetch<T> {
    NotModified,
    Fresh { value: T, validator: Option<String> },
}

impl<T> ConditionalFetch<T> {
    pub fn try_map<U>(self, convert: impl FnOnce(T) -> Result<U>) -> Result<ConditionalFetch<U>> {
        match self {
            Self::NotModified => Ok(ConditionalFetch::NotModified),
            Self::Fresh { value, validator } => {
                Ok(ConditionalFetch::Fresh { value: convert(value)?, validator })
            }
        }
    }
}

pub fn response_etag(headers: &HeaderMap) -> Result<Option<String>> {
    match read_etag(headers) {
        ValidatorReading::Valid(etag) => Ok(Some(etag)),
        ValidatorReading::Absent => Ok(None),
        ValidatorReading::Malformed => Err(invalid(MALFORMED_RESPONSE_VALIDATOR)),
    }
}

// see NGG-336: commit `pending` only after the triggered sweep completes.
#[derive(Debug, Clone, PartialEq)]
pub struct InboxSignalPoll {
    pub signal: InboxSignal,
    pub pending: Vec<ValidatorCapture>,
}

pub type ProbeFingerprint = fn(&Value, &HeaderMap) -> Result<Option<String>>;

pub struct ValidatorCache {
    entries: Mutex<BoundedFifoMap<CachedValidator>>,
}

impl ValidatorCache {
    pub fn new() -> Result<Self> {
        Ok(Self { entries: Mutex::new(BoundedFifoMap::new(MAX_CACHED_VALIDATORS)?) })
    }

    fn locked(&self) -> Result<MutexGuard<'_, BoundedFifoMap<CachedValidator>>> {
        self.entries.lock().map_err(|_| invalid(POISONED_VALIDATOR_CACHE))
    }

    pub fn seed(&self, account_scope: &str, records: &[ConditionalValidatorRecord]) -> Result<()> {
        for record in records {
            check_record(account_scope, record)?;
        }
        let mut accepted: Vec<&ConditionalValidatorRecord> = records.iter().collect();
        accepted.sort_by_key(|record| record.stored_at());
        let mut entries = self.locked()?;
        for record in accepted {
            replace_entry(&mut entries, record);
        }
        Ok(())
    }

    pub fn commit(&self, account_scope: &str, captures: &[ValidatorCapture]) -> Result<()> {
        for capture in captures {
            if capture.account_scope() != account_scope {
                return Err(invalid(FOREIGN_VALIDATOR_RECORD));
            }
            if let ValidatorCapture::Stored(record) = capture {
                check_record(account_scope, record)?;
            }
        }
        let mut entries = self.locked()?;
        for capture in captures {
            match capture {
                ValidatorCapture::Stored(record) => replace_entry(&mut entries, record),
                ValidatorCapture::Absent(slot) | ValidatorCapture::Rejected(slot) => {
                    entries.remove(slot.request_key());
                }
            }
        }
        Ok(())
    }

    pub fn lookup(&self, key: &RequestKey) -> Result<Option<CachedValidator>> {
        Ok(self.locked()?.get(key.as_str()).cloned())
    }

    pub fn holds(&self, key: &RequestKey, sent: &CachedValidator) -> Result<bool> {
        Ok(self.locked()?.get(key.as_str()).is_some_and(|cached| cached.same_validator(sent)))
    }

    pub fn holds_fingerprint(&self, key: &RequestKey, fingerprint: &str) -> Result<bool> {
        Ok(self.locked()?.get(key.as_str()).is_some_and(|cached| {
            cached.etag.as_deref() == Some(fingerprint) && cached.last_modified.is_none()
        }))
    }

    pub fn capture(
        account_scope: &str,
        key: &RequestKey,
        headers: &HeaderMap,
        stored_at: i64,
    ) -> Result<ValidatorCapture> {
        match (read_etag(headers), read_last_modified(headers)) {
            (ValidatorReading::Malformed, _) | (_, ValidatorReading::Malformed) => {
                Ok(ValidatorCapture::Rejected(slot(account_scope, key)))
            }
            (ValidatorReading::Absent, ValidatorReading::Absent) => {
                Ok(ValidatorCapture::Absent(slot(account_scope, key)))
            }
            (etag, last_modified) => stored(
                account_scope,
                key,
                CachedValidator {
                    etag: reading_value(etag),
                    last_modified: reading_value(last_modified),
                    stored_at,
                },
            ),
        }
    }

    pub fn capture_fingerprint(
        account_scope: &str,
        key: &RequestKey,
        fingerprint: Option<String>,
        stored_at: i64,
    ) -> Result<ValidatorCapture> {
        match fingerprint.map(|value| quoted_fingerprint(&value)) {
            None => Ok(ValidatorCapture::Absent(slot(account_scope, key))),
            Some(quoted) if !is_valid_etag(quoted.as_bytes()) => {
                Ok(ValidatorCapture::Rejected(slot(account_scope, key)))
            }
            Some(quoted) => stored(
                account_scope,
                key,
                CachedValidator { etag: Some(quoted), last_modified: None, stored_at },
            ),
        }
    }

    pub fn records(&self, account_scope: &str) -> Result<Vec<ConditionalValidatorRecord>> {
        self.locked()?
            .ordered()
            .map(|(key, validator)| validator.record(account_scope, key))
            .collect()
    }

    pub fn len(&self) -> Result<usize> {
        Ok(self.locked()?.len())
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.locked()?.is_empty())
    }
}

pub fn quoted_fingerprint(fingerprint: &str) -> String {
    format!("{FINGERPRINT_QUOTE}{fingerprint}{FINGERPRINT_QUOTE}")
}

fn slot(account_scope: &str, key: &RequestKey) -> ValidatorSlot {
    ValidatorSlot { account_scope: account_scope.to_owned(), request_key: key.as_str().to_owned() }
}

fn stored(
    account_scope: &str,
    key: &RequestKey,
    validator: CachedValidator,
) -> Result<ValidatorCapture> {
    Ok(ValidatorCapture::Stored(Box::new(validator.record(account_scope, key.as_str())?)))
}

fn check_record(account_scope: &str, record: &ConditionalValidatorRecord) -> Result<()> {
    if record.account_scope() != account_scope {
        return Err(invalid(FOREIGN_VALIDATOR_RECORD));
    }
    let etag_valid = record.etag().is_none_or(|etag| is_valid_etag(etag.as_bytes()));
    let last_modified_valid =
        record.last_modified().is_none_or(|value| is_valid_last_modified(value.as_bytes()));
    if !etag_valid || !last_modified_valid {
        return Err(invalid(MALFORMED_SEEDED_VALIDATOR));
    }
    Ok(())
}

fn replace_entry(
    entries: &mut BoundedFifoMap<CachedValidator>,
    record: &ConditionalValidatorRecord,
) {
    entries.remove(record.request_key());
    entries.insert(
        record.request_key(),
        CachedValidator {
            etag: record.etag().map(str::to_owned),
            last_modified: record.last_modified().map(str::to_owned),
            stored_at: record.stored_at(),
        },
    );
}

fn reading_value(reading: ValidatorReading) -> Option<String> {
    match reading {
        ValidatorReading::Valid(value) => Some(value),
        ValidatorReading::Absent | ValidatorReading::Malformed => None,
    }
}

fn encoded(value: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(value).map_err(|_| invalid(UNENCODABLE_VALIDATOR))
}
