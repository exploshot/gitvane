use std::error::Error as StdError;

use reqwest::{StatusCode, header::HeaderMap};

use crate::transport::headers::{
    HeaderReading, RATE_LIMIT_REMAINING_HEADERS, RETRY_AFTER_HEADER, read_first_numeric_header,
};

pub const MAX_DIAGNOSTIC_CHAIN_BYTES: usize = 4_096;

const TRUST_MARKERS: [&str; 8] = [
    "certificate",
    "certverification",
    "cert verify",
    "self-signed",
    "self signed",
    "unknownissuer",
    "notvalidfor",
    "tls",
];
const PROXY_MARKERS: [&str; 3] = ["proxy", "connect_proxy", "tunnel"];
const PROXY_AUTH_MARKERS: [&str; 3] = ["407", "proxy authentication", "proxy auth"];
const DNS_MARKERS: [&str; 4] = ["dns", "name resolution", "failed to lookup", "nodename"];
const TIMEOUT_MARKERS: [&str; 2] = ["timed out", "timeout"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    Stored,
    Supplied,
}

impl CredentialSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Supplied => "supplied",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyExpectation {
    Json,
    Opaque,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionFailure {
    Dns,
    Timeout,
    Trust,
    Proxy,
    ProxyAuthentication,
    Routing,
    Redirect,
    Moved,
    NotFound,
    Authentication,
    Authorization,
    RateLimited,
    UnsupportedVersion,
    ServerUnavailable,
    EmptyResponse,
    MalformedResponse,
    Protocol,
    Unclassified,
}

impl ConnectionFailure {
    pub fn detail_for(self, source: CredentialSource, resource: Option<&str>) -> String {
        match (self, resource) {
            (Self::Authentication, _) => {
                format!("the {} credential was rejected by the provider", source.label())
            }
            (Self::Authorization, _) => {
                format!("the {} credential lacks the required scope", source.label())
            }
            (Self::NotFound, Some(resource)) => {
                format!("the requested {resource} was not found")
            }
            (Self::Moved, Some(resource)) => format!(
                "the {resource} has moved permanently; the redirect was not followed, \
                 refresh the repository link"
            ),
            (other, _) => other.detail().to_owned(),
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::Dns => "the provider host name could not be resolved",
            Self::Timeout => "the provider did not answer within the configured timeout",
            Self::Trust => {
                "the provider certificate was not trusted; add its CA under Trusted CA certificate (PEM)"
            }
            Self::Proxy => "the configured proxy refused or failed the connection",
            Self::ProxyAuthentication => "the configured proxy rejected its authentication",
            Self::Routing => "the provider host could not be reached",
            Self::Redirect => "the provider redirected the request to another location",
            Self::Moved => "the resource has moved permanently; the redirect was not followed",
            Self::NotFound => "the requested resource was not found",
            Self::Authentication => "the stored credential was rejected by the provider",
            Self::Authorization => "the stored credential lacks the required scope",
            Self::RateLimited => "the provider rate limit is exhausted",
            Self::UnsupportedVersion => "the provider version does not support this endpoint",
            Self::ServerUnavailable => "the provider reported a server-side failure",
            Self::EmptyResponse => "the provider returned an empty response",
            Self::MalformedResponse => "the provider returned a body that is not valid JSON",
            Self::Protocol => "the provider response did not match the expected contract",
            Self::Unclassified => {
                "the provider transport failure could not be classified; its delivery is unknown"
            }
        }
    }

    pub fn halves_page(self) -> bool {
        matches!(self, Self::Timeout | Self::ServerUnavailable | Self::MalformedResponse)
    }

    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::Timeout
                | Self::RateLimited
                | Self::ServerUnavailable
                | Self::EmptyResponse
                | Self::Routing
                | Self::Unclassified
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteDelivery {
    NeverSent,
    Unconfirmed,
    Answered,
    Rejected,
}

impl WriteDelivery {
    pub fn across(self, attempt: Self) -> Self {
        match (self, attempt) {
            (Self::Unconfirmed, _) | (_, Self::Unconfirmed) => Self::Unconfirmed,
            (Self::Answered, _) | (_, Self::Answered) => Self::Answered,
            (Self::Rejected, _) | (_, Self::Rejected) => Self::Rejected,
            (Self::NeverSent, Self::NeverSent) => Self::NeverSent,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ErrorSignature {
    pub timeout: bool,
    pub connect: bool,
    pub redirect: bool,
    pub decode: bool,
    pub chain: String,
}

fn truncate_to_char_boundary(value: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(value.len());
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

pub fn build_diagnostic_chain<'a>(segments: impl Iterator<Item = &'a str>) -> String {
    let mut chain = String::new();
    for segment in segments {
        let remaining = MAX_DIAGNOSTIC_CHAIN_BYTES.saturating_sub(chain.len());
        if remaining == 0 {
            break;
        }
        let rendered = segment.to_ascii_lowercase();
        chain.push_str(truncate_to_char_boundary(&rendered, remaining));
        if chain.len() < MAX_DIAGNOSTIC_CHAIN_BYTES {
            chain.push(' ');
        }
    }
    chain
}

impl ErrorSignature {
    pub fn from_transport_error(error: &reqwest::Error) -> Self {
        let mut rendered = Vec::new();
        let mut source: Option<&dyn StdError> = error.source();
        while let Some(current) = source {
            rendered.push(current.to_string());
            source = current.source();
        }
        let chain = build_diagnostic_chain(rendered.iter().map(String::as_str));
        Self {
            timeout: error.is_timeout(),
            connect: error.is_connect(),
            redirect: error.is_redirect(),
            decode: error.is_decode(),
            chain,
        }
    }

    pub fn delivery(&self, response_received: bool) -> WriteDelivery {
        if self.connect && !response_received {
            WriteDelivery::NeverSent
        } else {
            WriteDelivery::Unconfirmed
        }
    }
}

pub fn classify_transport(signature: &ErrorSignature) -> ConnectionFailure {
    let contains = |markers: &[&str]| markers.iter().any(|marker| signature.chain.contains(marker));
    if signature.redirect {
        return ConnectionFailure::Redirect;
    }
    if signature.timeout {
        return ConnectionFailure::Timeout;
    }
    if signature.decode {
        return ConnectionFailure::Protocol;
    }
    if contains(&PROXY_AUTH_MARKERS) {
        return ConnectionFailure::ProxyAuthentication;
    }
    if contains(&TRUST_MARKERS) {
        return ConnectionFailure::Trust;
    }
    if contains(&PROXY_MARKERS) {
        return ConnectionFailure::Proxy;
    }
    if contains(&TIMEOUT_MARKERS) {
        return ConnectionFailure::Timeout;
    }
    if contains(&DNS_MARKERS) {
        return ConnectionFailure::Dns;
    }
    if signature.connect {
        return ConnectionFailure::Routing;
    }
    ConnectionFailure::Unclassified
}

const NOT_MODIFIED: u16 = 304;
const MOVED_PERMANENTLY: u16 = 301;
const PERMANENT_REDIRECT: u16 = 308;
const BAD_REQUEST: u16 = 400;
const UNAUTHORIZED: u16 = 401;
const FORBIDDEN: u16 = 403;
const NOT_FOUND: u16 = 404;
const METHOD_NOT_ALLOWED: u16 = 405;
const PROXY_AUTHENTICATION: u16 = 407;
const CONFLICT: u16 = 409;
const GONE: u16 = 410;
const UNPROCESSABLE: u16 = 422;
const TOO_MANY_REQUESTS: u16 = 429;
const EXHAUSTED_BUDGET: u64 = 0;
pub const MAX_RATE_LIMIT_MESSAGE_SCAN_BYTES: usize = 4_096;
const SECONDARY_RATE_LIMIT_MARKERS: [&[u8]; 2] = [b"secondary rate limit", b"abuse detection"];

pub fn is_secondary_rate_limit(status: StatusCode, headers: &HeaderMap) -> bool {
    status.as_u16() == FORBIDDEN
        && headers.contains_key(RETRY_AFTER_HEADER)
        && read_first_numeric_header(headers, &RATE_LIMIT_REMAINING_HEADERS)
            == HeaderReading::Value(EXHAUSTED_BUDGET)
}

fn names_secondary_rate_limit(body: &[u8]) -> bool {
    let scanned = &body[..body.len().min(MAX_RATE_LIMIT_MESSAGE_SCAN_BYTES)];
    let lowered = scanned.to_ascii_lowercase();
    SECONDARY_RATE_LIMIT_MARKERS
        .iter()
        .any(|marker| lowered.windows(marker.len()).any(|window| window == *marker))
}

pub fn is_write_refusal_status(status: StatusCode) -> bool {
    matches!(
        status.as_u16(),
        BAD_REQUEST | NOT_FOUND | METHOD_NOT_ALLOWED | CONFLICT | GONE | UNPROCESSABLE
    )
}

pub fn classify_status(status: StatusCode, headers: &HeaderMap) -> Option<ConnectionFailure> {
    let code = status.as_u16();
    if status.is_success() {
        return None;
    }
    let exhausted = code == FORBIDDEN
        && read_first_numeric_header(headers, &RATE_LIMIT_REMAINING_HEADERS)
            == HeaderReading::Value(EXHAUSTED_BUDGET);
    match code {
        MOVED_PERMANENTLY | PERMANENT_REDIRECT => Some(ConnectionFailure::Moved),
        _ if status.is_redirection() => Some(ConnectionFailure::Redirect),
        TOO_MANY_REQUESTS => Some(ConnectionFailure::RateLimited),
        FORBIDDEN if exhausted || is_secondary_rate_limit(status, headers) => {
            Some(ConnectionFailure::RateLimited)
        }
        UNAUTHORIZED => Some(ConnectionFailure::Authentication),
        PROXY_AUTHENTICATION => Some(ConnectionFailure::ProxyAuthentication),
        FORBIDDEN => Some(ConnectionFailure::Authorization),
        NOT_FOUND => Some(ConnectionFailure::NotFound),
        CONFLICT | UNPROCESSABLE => Some(ConnectionFailure::Protocol),
        _ if status.is_server_error() => Some(ConnectionFailure::ServerUnavailable),
        _ => Some(ConnectionFailure::Protocol),
    }
}

// a GitHub secondary limit may carry only its message body.
pub fn classify_response(
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
) -> Option<ConnectionFailure> {
    if is_body_secondary_rate_limit(status, headers, body) {
        return Some(ConnectionFailure::RateLimited);
    }
    classify_status(status, headers)
}

pub fn is_body_secondary_rate_limit(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> bool {
    classify_status(status, headers) == Some(ConnectionFailure::Authorization)
        && names_secondary_rate_limit(body)
}

pub fn classify_conditional_response(
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
    validator_sent: bool,
    expectation: BodyExpectation,
) -> Option<ConnectionFailure> {
    if validator_sent && status.as_u16() == NOT_MODIFIED {
        return None;
    }
    if expectation == BodyExpectation::Json && status == StatusCode::OK && body.is_empty() {
        return Some(ConnectionFailure::EmptyResponse);
    }
    classify_response(status, headers, body)
}

pub fn status_delivery(status: StatusCode) -> WriteDelivery {
    let code = status.as_u16();
    if code == TOO_MANY_REQUESTS {
        return WriteDelivery::Rejected;
    }
    if status.is_server_error() {
        return WriteDelivery::Unconfirmed;
    }
    WriteDelivery::Answered
}
