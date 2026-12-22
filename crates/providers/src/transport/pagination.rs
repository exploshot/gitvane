use std::collections::BTreeSet;

use reqwest::{Url, header::HeaderMap};
use shared_errors::{Error, Result};

use crate::transport::{
    headers::{
        HeaderReading, MALFORMED_NUMERIC_HEADER, RATE_LIMIT_LIMIT_HEADERS,
        RATE_LIMIT_REMAINING_HEADERS, RATE_LIMIT_RESET_HEADERS, first_numeric_header,
        read_numeric_header,
    },
    origin::InstanceOrigin,
};

pub const LINK_HEADER: &str = "link";
pub const NEXT_RELATION: &str = "next";
pub const MAX_LINK_HEADER_BYTES: usize = 8_192;
pub const MAX_LINK_ENTRIES: usize = 16;
pub const DEFAULT_PAGE_SIZE: u32 = 100;
pub const FORGEJO_PAGE_SIZE: u32 = 50;
pub const PAGE_PARAMETER: &str = "page";
pub const FORGEJO_PAGE_SIZE_PARAMETER: &str = "limit";
const TOTAL_COUNT_HEADER: &str = "x-total-count";
pub const MAX_PROVIDER_PAGE_NUMBER: u32 = 10_000;

const ENTRY_SEPARATOR: char = ',';
const PARAMETER_SEPARATOR: char = ';';
const RELATION_PARAMETER: &str = "rel";
const CROSS_ORIGIN_NEXT_PAGE: &str = "next page link left the configured provider origin";
const MALFORMED_LINK_HEADER: &str = "provider pagination header is malformed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageCursor {
    First,
    Next(Url),
    Walk { url: Url, visited_pages: BTreeSet<u32> },
}

impl PageCursor {
    pub fn from_next(raw: &str) -> Result<Self> {
        if raw.len() > crate::transport::origin::MAX_REQUEST_URL_BYTES {
            return Err(malformed());
        }
        Url::parse(raw).map(Self::Next).map_err(|_| malformed())
    }

    pub(crate) fn take_sweep(&mut self) -> Option<String> {
        match self {
            Self::First => None,
            Self::Next(url) | Self::Walk { url, .. } => {
                let sweep = url.fragment().map(str::to_owned);
                url.set_fragment(None);
                sweep
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<Url>,
    pub rate_limit: RateLimit,
    pub(crate) visited_pages: BTreeSet<u32>,
}

impl<T> Page<T> {
    pub fn cursor(&self) -> Option<PageCursor> {
        self.next
            .clone()
            .map(|url| PageCursor::Walk { url, visited_pages: self.visited_pages.clone() })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RateLimit {
    pub limit: Option<u64>,
    pub remaining: Option<u64>,
    pub reset_epoch_seconds: Option<u64>,
}

impl RateLimit {
    pub fn from_headers(headers: &HeaderMap) -> Result<Self> {
        let limit = first_numeric_header(headers, &RATE_LIMIT_LIMIT_HEADERS)?;
        let remaining = first_numeric_header(headers, &RATE_LIMIT_REMAINING_HEADERS)?;
        let reset_epoch_seconds = first_numeric_header(headers, &RATE_LIMIT_RESET_HEADERS)?;
        Ok(Self { limit, remaining, reset_epoch_seconds })
    }

    pub fn exhausted(&self) -> bool {
        self.remaining == Some(0)
    }
}

pub(crate) fn next_counted_page(
    headers: &HeaderMap,
    url: &Url,
    current_page: u32,
    items: usize,
) -> Result<Option<Url>> {
    if headers.contains_key(LINK_HEADER) || items == 0 {
        return Ok(None);
    }
    let total = match read_numeric_header(headers, TOTAL_COUNT_HEADER) {
        HeaderReading::Absent => return Ok(None),
        HeaderReading::Value(total) => total,
        HeaderReading::Malformed => {
            return Err(Error::Validation { reason: MALFORMED_NUMERIC_HEADER.to_owned() });
        }
    };
    let page_size = u64::from(FORGEJO_PAGE_SIZE);
    let items = items as u64;
    let page_is_the_total = items >= page_size && total == items;
    if u64::from(current_page) * page_size >= total && !page_is_the_total {
        return Ok(None);
    }
    let filters: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != PAGE_PARAMETER)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let mut next = url.clone();
    next.query_pairs_mut()
        .clear()
        .extend_pairs(filters)
        .append_pair(PAGE_PARAMETER, &(current_page + 1).to_string());
    Ok(Some(next))
}

fn malformed() -> Error {
    Error::Validation { reason: MALFORMED_LINK_HEADER.to_owned() }
}

fn split_quoted(value: &str, separator: u8) -> Result<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, byte) in value.bytes().enumerate() {
        if escaped {
            escaped = false;
        } else if quoted && byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            quoted = !quoted;
        } else if byte == separator && !quoted {
            parts.push(&value[start..index]);
            start = index + 1;
        }
    }
    if quoted || escaped {
        return Err(malformed());
    }
    parts.push(&value[start..]);
    Ok(parts)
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
        for entry in split_quoted(raw, ENTRY_SEPARATOR as u8)? {
            entries += 1;
            if entries > MAX_LINK_ENTRIES {
                return Err(malformed());
            }
            let mut parameters = split_quoted(entry, PARAMETER_SEPARATOR as u8)?.into_iter();
            let target = parameters.next().ok_or_else(malformed)?.trim();
            let target = target
                .strip_prefix('<')
                .and_then(|target| target.strip_suffix('>'))
                .ok_or_else(malformed)?;
            let mut is_next = false;
            let mut relation_seen = false;
            for parameter in parameters {
                let (name, value) = parameter.split_once('=').ok_or_else(malformed)?;
                if name.trim().eq_ignore_ascii_case(RELATION_PARAMETER) {
                    if relation_seen {
                        return Err(malformed());
                    }
                    relation_seen = true;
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
