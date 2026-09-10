use std::error::Error as StdError;

use reqwest::{header::HeaderMap, StatusCode};

use crate::transport::{
    headers::{read_first_numeric_header, HeaderReading, RATE_LIMIT_REMAINING_HEADERS},
    rate_limit::retry_advice,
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
const DNS_MARKERS: [&str; 4] = ["dns", "name resolution", "failed to lookup", "nodename"];
const TIMEOUT_MARKERS: [&str; 2] = ["timed out", "timeout"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionFailure {
    Dns,
    Timeout,
    Trust,
    Proxy,
    Routing,
    Redirect,
    Authentication,
    Authorization,
    RateLimited,
    UnsupportedVersion,
    ServerUnavailable,
    Protocol,
}

impl ConnectionFailure {
    pub fn detail(self) -> &'static str {
        match self {
            Self::Dns => "the provider host name could not be resolved",
            Self::Timeout => "the provider did not answer within the configured timeout",
            Self::Trust => "the provider certificate was not trusted by the configured trust store",
            Self::Proxy => "the configured proxy refused or failed the connection",
            Self::Routing => "the provider host could not be reached",
            Self::Redirect => "the provider redirected the request to another location",
            Self::Authentication => "the stored credential was rejected by the provider",
            Self::Authorization => "the stored credential lacks the required scope",
            Self::RateLimited => "the provider rate limit is exhausted",
            Self::UnsupportedVersion => "the provider version does not support this endpoint",
            Self::ServerUnavailable => "the provider reported a server-side failure",
            Self::Protocol => "the provider response did not match the expected contract",
        }
    }

    pub fn retryable(self) -> bool {
        matches!(self, Self::Timeout | Self::RateLimited | Self::ServerUnavailable | Self::Routing)
    }

    pub fn delivery(self) -> WriteDelivery {
        match self {
            Self::Dns | Self::Trust | Self::Proxy | Self::Routing => WriteDelivery::NeverSent,
            Self::Timeout | Self::Protocol | Self::ServerUnavailable => WriteDelivery::Unconfirmed,
            Self::Redirect
            | Self::Authentication
            | Self::Authorization
            | Self::RateLimited
            | Self::UnsupportedVersion => WriteDelivery::Answered,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteDelivery {
    NeverSent,
    Unconfirmed,
    Answered,
}

#[derive(Debug, Clone, Default)]
pub struct ErrorSignature {
    pub timeout: bool,
    pub connect: bool,
    pub redirect: bool,
    pub decode: bool,
    pub chain: String,
}

impl ErrorSignature {
    pub fn from_transport_error(error: &reqwest::Error) -> Self {
        let mut chain = String::new();
        let mut source: Option<&dyn StdError> = Some(error);
        while let Some(current) = source {
            let rendered = current.to_string().to_ascii_lowercase();
            if chain.len() + rendered.len() <= MAX_DIAGNOSTIC_CHAIN_BYTES {
                chain.push_str(&rendered);
                chain.push(' ');
            }
            source = current.source();
        }
        Self {
            timeout: error.is_timeout(),
            connect: error.is_connect(),
            redirect: error.is_redirect(),
            decode: error.is_decode(),
            chain,
        }
    }
}

pub fn classify_transport(signature: &ErrorSignature) -> ConnectionFailure {
    let contains = |markers: &[&str]| markers.iter().any(|marker| signature.chain.contains(marker));
    if signature.redirect {
        return ConnectionFailure::Redirect;
    }
    if contains(&TRUST_MARKERS) {
        return ConnectionFailure::Trust;
    }
    if contains(&PROXY_MARKERS) {
        return ConnectionFailure::Proxy;
    }
    if signature.timeout || contains(&TIMEOUT_MARKERS) {
        return ConnectionFailure::Timeout;
    }
    if contains(&DNS_MARKERS) {
        return ConnectionFailure::Dns;
    }
    if signature.connect {
        return ConnectionFailure::Routing;
    }
    if signature.decode {
        return ConnectionFailure::Protocol;
    }
    ConnectionFailure::Routing
}

const UNAUTHORIZED: u16 = 401;
const FORBIDDEN: u16 = 403;
const NOT_FOUND: u16 = 404;
const PROXY_AUTHENTICATION: u16 = 407;
const CONFLICT: u16 = 409;
const UNPROCESSABLE: u16 = 422;
const TOO_MANY_REQUESTS: u16 = 429;
const SERVICE_UNAVAILABLE: u16 = 503;
const EXHAUSTED_BUDGET: u64 = 0;

pub fn classify_status(status: StatusCode, headers: &HeaderMap) -> Option<ConnectionFailure> {
    let code = status.as_u16();
    if status.is_success() {
        return None;
    }
    let exhausted = code == FORBIDDEN
        && read_first_numeric_header(headers, &RATE_LIMIT_REMAINING_HEADERS)
            == HeaderReading::Value(EXHAUSTED_BUDGET);
    match code {
        _ if status.is_redirection() => Some(ConnectionFailure::Redirect),
        TOO_MANY_REQUESTS => Some(ConnectionFailure::RateLimited),
        FORBIDDEN if exhausted => Some(ConnectionFailure::RateLimited),
        UNAUTHORIZED => Some(ConnectionFailure::Authentication),
        PROXY_AUTHENTICATION => Some(ConnectionFailure::Proxy),
        FORBIDDEN => Some(ConnectionFailure::Authorization),
        NOT_FOUND | CONFLICT | UNPROCESSABLE => Some(ConnectionFailure::Protocol),
        _ if status.is_server_error() => Some(ConnectionFailure::ServerUnavailable),
        _ => Some(ConnectionFailure::Protocol),
    }
}

pub fn status_delivery(status: StatusCode, headers: &HeaderMap) -> WriteDelivery {
    let code = status.as_u16();
    if code == TOO_MANY_REQUESTS {
        return WriteDelivery::NeverSent;
    }
    if code == SERVICE_UNAVAILABLE && retry_advice(headers).seconds().is_some() {
        return WriteDelivery::NeverSent;
    }
    if status.is_server_error() {
        return WriteDelivery::Unconfirmed;
    }
    WriteDelivery::Answered
}
