use reqwest::{header::HeaderMap, Url};
use shared_errors::{Error, Result};

use crate::transport::origin::InstanceOrigin;

pub const LINK_HEADER: &str = "link";
pub const NEXT_RELATION: &str = "next";
pub const MAX_LINK_HEADER_BYTES: usize = 8_192;
pub const MAX_LINK_ENTRIES: usize = 16;
pub const DEFAULT_PAGE_SIZE: u32 = 100;
pub const MAX_PAGE_WALK: u32 = 100;

const ENTRY_SEPARATOR: char = ',';
const PARAMETER_SEPARATOR: char = ';';
const RELATION_PARAMETER: &str = "rel";
const CROSS_ORIGIN_NEXT_PAGE: &str = "next page link left the configured provider origin";
const MALFORMED_LINK_HEADER: &str = "provider pagination header is malformed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageCursor {
    First,
    Next(Url),
}

impl PageCursor {
    pub fn from_next(raw: &str) -> Result<Self> {
        if raw.len() > crate::transport::origin::MAX_REQUEST_URL_BYTES {
            return Err(malformed());
        }
        Url::parse(raw).map(Self::Next).map_err(|_| malformed())
    }
}

#[derive(Debug, Clone)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<Url>,
    pub rate_limit: RateLimit,
}

impl<T> Page<T> {
    pub fn cursor(&self) -> Option<PageCursor> {
        self.next.clone().map(PageCursor::Next)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RateLimit {
    pub limit: Option<u64>,
    pub remaining: Option<u64>,
    pub reset_epoch_seconds: Option<u64>,
    pub retry_after_seconds: Option<u64>,
}

const RATE_LIMIT_HEADERS: [(&str, &str); 2] =
    [("x-ratelimit-limit", "x-ratelimit-remaining"), ("ratelimit-limit", "ratelimit-remaining")];
const RESET_HEADERS: [&str; 2] = ["x-ratelimit-reset", "ratelimit-reset"];
const RETRY_AFTER_HEADER: &str = "retry-after";

impl RateLimit {
    pub fn from_headers(headers: &HeaderMap) -> Result<Self> {
        let mut limit = None;
        let mut remaining = None;
        for (limit_name, remaining_name) in RATE_LIMIT_HEADERS {
            let supplied_limit = numeric_header(headers, limit_name)?;
            let supplied_remaining = numeric_header(headers, remaining_name)?;
            limit = limit.or(supplied_limit);
            remaining = remaining.or(supplied_remaining);
        }
        let mut reset = None;
        for name in RESET_HEADERS {
            reset = reset.or(numeric_header(headers, name)?);
        }
        Ok(Self {
            limit,
            remaining,
            reset_epoch_seconds: reset,
            retry_after_seconds: numeric_header(headers, RETRY_AFTER_HEADER)?,
        })
    }

    pub fn exhausted(&self) -> bool {
        self.remaining == Some(0)
    }
}

fn numeric_header(headers: &HeaderMap, name: &str) -> Result<Option<u64>> {
    let Some(value) = headers.get(name) else {
        return Ok(None);
    };
    let text = value.to_str().map_err(|_| malformed())?;
    text.trim().parse().map(Some).map_err(|_| malformed())
}

fn malformed() -> Error {
    Error::Validation { reason: MALFORMED_LINK_HEADER.to_owned() }
}

pub fn next_page(headers: &HeaderMap, origin: &InstanceOrigin) -> Result<Option<Url>> {
    let mut next = None;
    let mut entries = 0;
    let mut bytes = 0;
    for raw in headers.get_all(LINK_HEADER).iter() {
        let raw = raw.to_str().map_err(|_| malformed())?;
        bytes += raw.len();
        if bytes > MAX_LINK_HEADER_BYTES {
            return Err(malformed());
        }
        for entry in raw.split(ENTRY_SEPARATOR) {
            entries += 1;
            if entries > MAX_LINK_ENTRIES {
                return Err(malformed());
            }
            let mut parameters = entry.split(PARAMETER_SEPARATOR);
            let target = parameters.next().ok_or_else(malformed)?.trim();
            let target = target
                .strip_prefix('<')
                .and_then(|target| target.strip_suffix('>'))
                .ok_or_else(malformed)?;
            let mut is_next = false;
            for parameter in parameters {
                let (name, value) = parameter.split_once('=').ok_or_else(malformed)?;
                if name.trim().eq_ignore_ascii_case(RELATION_PARAMETER) {
                    is_next = value
                        .trim()
                        .trim_matches('"')
                        .split_ascii_whitespace()
                        .any(|relation| relation.eq_ignore_ascii_case(NEXT_RELATION));
                }
            }
            if is_next {
                let url = Url::parse(target).map_err(|_| malformed())?;
                if !origin.contains(&url) {
                    return Err(Error::Validation { reason: CROSS_ORIGIN_NEXT_PAGE.to_owned() });
                }
                if next.is_some() {
                    return Err(malformed());
                }
                next = Some(url);
            }
        }
    }
    Ok(next)
}
