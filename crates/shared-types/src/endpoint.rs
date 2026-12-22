use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE_SCHEME: &str = "file";
pub const REMOTE_SCHEME: &str = "remote";
const SECURE_WEB_SCHEME: &str = "https";
pub const FILE_LOCAL_AUTHORITY: &str = "localhost";

pub const REASON_INPUT_EMPTY: &str = "repository endpoint must not be empty";
pub const REASON_SCHEME_UNSUPPORTED: &str = "repository endpoint scheme is not supported";
pub const REASON_FILE_AUTHORITY_UNSUPPORTED: &str =
    "file endpoint authority must be empty or localhost";
pub const REASON_PATH_NOT_ABSOLUTE: &str = "repository endpoint path must be absolute";
pub const REASON_PARENT_SEGMENT: &str =
    "repository endpoint path must not contain a parent segment";
pub const REASON_PERCENT_ESCAPE_INVALID: &str =
    "repository endpoint contains an invalid percent escape";
pub const REASON_PERCENT_ESCAPE_NOT_UTF8: &str =
    "repository endpoint percent escapes must decode to UTF-8";
pub const REASON_NUL_BYTE: &str = "repository endpoint path must not contain a NUL byte";
pub const REASON_HOST_EMPTY: &str = "remote endpoint host must not be empty";
pub const REASON_HOST_INVALID: &str = "remote endpoint host must be an ASCII alias";
pub const REASON_PORT_INVALID: &str = "remote endpoint port must be between 1 and 65535";

pub const REASON_PATH_NOT_UTF8: &str = "repository endpoint path must be valid UTF-8";

pub const REPOSITORY_ENDPOINT_PARSE_REFUSAL_REASONS: &[&str] = &[
    REASON_INPUT_EMPTY,
    REASON_SCHEME_UNSUPPORTED,
    REASON_FILE_AUTHORITY_UNSUPPORTED,
    REASON_PATH_NOT_ABSOLUTE,
    REASON_PARENT_SEGMENT,
    REASON_PERCENT_ESCAPE_INVALID,
    REASON_PERCENT_ESCAPE_NOT_UTF8,
    REASON_NUL_BYTE,
    REASON_HOST_EMPTY,
    REASON_HOST_INVALID,
    REASON_PORT_INVALID,
];

const SCHEME_SEPARATOR: &str = "://";
const PATH_SEPARATOR: char = '/';
const PATH_SEPARATOR_TEXT: &str = "/";
const PORT_SEPARATOR: char = ':';
const IPV6_OPEN: char = '[';
const IPV6_CLOSE: char = ']';
const PARENT_SEGMENT: &str = "..";
const CURRENT_SEGMENT: &str = ".";
const PERCENT_CHARACTER: char = '%';
const PERCENT_BYTE: u8 = b'%';
const PERCENT_ESCAPE_LENGTH: usize = 2;
const PERCENT_ESCAPE_RADIX: u32 = 16;
const NUL_BYTE: u8 = 0;
const MINIMUM_PORT: u16 = 1;
const MAXIMUM_UTF8_CHARACTER_BYTES: usize = 4;
const SCHEME_EXTRA_CHARACTERS: [char; 3] = ['+', '-', '.'];
const HOST_EXTRA_CHARACTERS: [char; 3] = ['.', '_', '-'];
const PERCENT_ENCODED_CHARACTERS: [char; 4] = ['%', '#', '?', ' '];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RepositoryEndpoint {
    Local { path: PathBuf },
    Remote { host: String, port: Option<u16>, path: String },
}

impl RepositoryEndpoint {
    pub fn local_path(&self) -> Option<&Path> {
        match self {
            Self::Local { path } => Some(path.as_path()),
            Self::Remote { .. } => None,
        }
    }
}

pub fn parse_repository_endpoint(input: &str) -> shared_errors::Result<RepositoryEndpoint> {
    if input.is_empty() {
        return Err(refusal(input, REASON_INPUT_EMPTY));
    }
    match split_scheme(input) {
        Some((scheme, rest)) if scheme == FILE_SCHEME => parse_file_endpoint(input, rest),
        Some((scheme, rest)) if scheme == REMOTE_SCHEME => parse_remote_endpoint(input, rest),
        Some(_) => Err(refusal(input, REASON_SCHEME_UNSUPPORTED)),
        None => parse_bare_path(input),
    }
}

pub fn is_remote_endpoint(input: &str) -> bool {
    split_scheme(input).is_some_and(|(scheme, _)| scheme == REMOTE_SCHEME)
}

pub fn repository_endpoint_uri(endpoint: &RepositoryEndpoint) -> shared_errors::Result<String> {
    match endpoint {
        RepositoryEndpoint::Local { path } => local_endpoint_uri(path),
        RepositoryEndpoint::Remote { host, port, path } => {
            let host = if host.contains(PORT_SEPARATOR) {
                format!("{IPV6_OPEN}{host}{IPV6_CLOSE}")
            } else {
                host.clone()
            };
            let authority = match port {
                Some(port) => format!("{host}{PORT_SEPARATOR}{port}"),
                None => host,
            };
            Ok(format!("{REMOTE_SCHEME}{SCHEME_SEPARATOR}{authority}{}", percent_encode(path)))
        }
    }
}

fn local_endpoint_uri(path: &Path) -> shared_errors::Result<String> {
    let text = path.to_str().ok_or(shared_errors::Error::RepositoryUriInvalid {
        input: path.to_string_lossy().into_owned(),
        reason: REASON_PATH_NOT_UTF8,
    })?;
    if text.starts_with(PATH_SEPARATOR) {
        return Ok(format!("{FILE_SCHEME}{SCHEME_SEPARATOR}{}", percent_encode(text)));
    }
    Ok(text.to_string())
}

fn split_scheme(input: &str) -> Option<(String, &str)> {
    let separator = input.find(SCHEME_SEPARATOR)?;
    let (scheme, rest) = input.split_at(separator);
    if !is_scheme_token(scheme) {
        return None;
    }
    Some((scheme.to_ascii_lowercase(), &rest[SCHEME_SEPARATOR.len()..]))
}

fn is_scheme_token(scheme: &str) -> bool {
    let mut characters = scheme.chars();
    match characters.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    characters.all(|character| {
        character.is_ascii_alphanumeric() || SCHEME_EXTRA_CHARACTERS.contains(&character)
    })
}

fn parse_file_endpoint(input: &str, rest: &str) -> shared_errors::Result<RepositoryEndpoint> {
    let (authority, path) = split_authority_and_path(rest);
    if !(authority.is_empty() || authority.eq_ignore_ascii_case(FILE_LOCAL_AUTHORITY)) {
        return Err(refusal(input, REASON_FILE_AUTHORITY_UNSUPPORTED));
    }
    let decoded = percent_decode(input, path)?;
    let normalized = normalize_absolute_path(input, &decoded)?;
    Ok(RepositoryEndpoint::Local { path: PathBuf::from(normalized) })
}

fn parse_remote_endpoint(input: &str, rest: &str) -> shared_errors::Result<RepositoryEndpoint> {
    let (authority, path) = split_authority_and_path(rest);
    let (host, port) = parse_authority(input, authority)?;
    let decoded = percent_decode(input, path)?;
    let path = normalize_absolute_path(input, &decoded)?;
    Ok(RepositoryEndpoint::Remote { host, port, path })
}

fn parse_bare_path(input: &str) -> shared_errors::Result<RepositoryEndpoint> {
    let segments = normalized_segments(input, input)?;
    let joined = segments.join(PATH_SEPARATOR_TEXT);
    let normalized = if input.starts_with(PATH_SEPARATOR) {
        format!("{PATH_SEPARATOR}{joined}")
    } else if joined.is_empty() {
        CURRENT_SEGMENT.to_string()
    } else {
        joined
    };
    Ok(RepositoryEndpoint::Local { path: PathBuf::from(normalized) })
}

fn split_authority_and_path(rest: &str) -> (&str, &str) {
    match rest.find(PATH_SEPARATOR) {
        Some(separator) => rest.split_at(separator),
        None => (rest, ""),
    }
}

fn parse_authority(input: &str, authority: &str) -> shared_errors::Result<(String, Option<u16>)> {
    if let Some(bracketed) = authority.strip_prefix(IPV6_OPEN) {
        return parse_bracketed_authority(input, bracketed);
    }
    let (host, port) = match authority.rfind(PORT_SEPARATOR) {
        Some(separator) => {
            let (host, port) = authority.split_at(separator);
            (host, Some(parse_port(input, port)?))
        }
        None => (authority, None),
    };
    if host.is_empty() {
        return Err(refusal(input, REASON_HOST_EMPTY));
    }
    if !is_host_alias(host) {
        return Err(refusal(input, REASON_HOST_INVALID));
    }
    Ok((host.to_ascii_lowercase(), port))
}

fn parse_bracketed_authority(
    input: &str,
    bracketed: &str,
) -> shared_errors::Result<(String, Option<u16>)> {
    let (address, rest) =
        bracketed.split_once(IPV6_CLOSE).ok_or_else(|| refusal(input, REASON_HOST_INVALID))?;
    let address =
        address.parse::<std::net::Ipv6Addr>().map_err(|_| refusal(input, REASON_HOST_INVALID))?;
    let port = if rest.is_empty() { None } else { Some(parse_port(input, rest)?) };
    Ok((address.to_string(), port))
}

fn parse_port(input: &str, separated: &str) -> shared_errors::Result<u16> {
    let port = separated
        .strip_prefix(PORT_SEPARATOR)
        .ok_or_else(|| refusal(input, REASON_PORT_INVALID))?;
    let port = port.parse::<u16>().map_err(|_| refusal(input, REASON_PORT_INVALID))?;
    if port < MINIMUM_PORT {
        return Err(refusal(input, REASON_PORT_INVALID));
    }
    Ok(port)
}

fn is_host_alias(host: &str) -> bool {
    let mut characters = host.chars();
    match characters.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    characters.all(|character| {
        character.is_ascii_alphanumeric() || HOST_EXTRA_CHARACTERS.contains(&character)
    })
}

pub fn percent_decode_component(value: &str) -> shared_errors::Result<String> {
    percent_decode(value, value)
}

fn percent_decode(input: &str, value: &str) -> shared_errors::Result<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte != PERCENT_BYTE {
            decoded.push(byte);
            index += 1;
            continue;
        }
        let start = index + PERCENT_CHARACTER.len_utf8();
        let end = start + PERCENT_ESCAPE_LENGTH;
        let escape =
            value.get(start..end).ok_or_else(|| refusal(input, REASON_PERCENT_ESCAPE_INVALID))?;
        if !escape.chars().all(|character| character.is_ascii_hexdigit()) {
            return Err(refusal(input, REASON_PERCENT_ESCAPE_INVALID));
        }
        let escaped = u8::from_str_radix(escape, PERCENT_ESCAPE_RADIX)
            .map_err(|_| refusal(input, REASON_PERCENT_ESCAPE_INVALID))?;
        decoded.push(escaped);
        index = end;
    }
    String::from_utf8(decoded).map_err(|_| refusal(input, REASON_PERCENT_ESCAPE_NOT_UTF8))
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for character in value.chars() {
        if !(character.is_ascii_control() || PERCENT_ENCODED_CHARACTERS.contains(&character)) {
            encoded.push(character);
            continue;
        }
        let mut buffer = [0_u8; MAXIMUM_UTF8_CHARACTER_BYTES];
        for byte in character.encode_utf8(&mut buffer).as_bytes() {
            encoded.push(PERCENT_CHARACTER);
            encoded.push_str(&format!("{byte:02X}"));
        }
    }
    encoded
}

fn normalize_absolute_path(input: &str, path: &str) -> shared_errors::Result<String> {
    if !path.starts_with(PATH_SEPARATOR) {
        return Err(refusal(input, REASON_PATH_NOT_ABSOLUTE));
    }
    let segments = normalized_segments(input, path)?;
    Ok(format!("{PATH_SEPARATOR}{}", segments.join(PATH_SEPARATOR_TEXT)))
}

fn normalized_segments<'a>(input: &str, path: &'a str) -> shared_errors::Result<Vec<&'a str>> {
    if path.as_bytes().contains(&NUL_BYTE) {
        return Err(refusal(input, REASON_NUL_BYTE));
    }
    let mut segments = Vec::new();
    for segment in path.split(PATH_SEPARATOR) {
        if segment.is_empty() || segment == CURRENT_SEGMENT {
            continue;
        }
        if segment == PARENT_SEGMENT {
            return Err(refusal(input, REASON_PARENT_SEGMENT));
        }
        segments.push(segment);
    }
    Ok(segments)
}

pub fn secure_web_url(address: &str) -> Option<url::Url> {
    url::Url::parse(address).ok().filter(|url| {
        url.scheme() == SECURE_WEB_SCHEME
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some_and(|host| !host.is_empty())
    })
}

fn refusal(input: &str, reason: &'static str) -> shared_errors::Error {
    shared_errors::Error::RepositoryUriInvalid { input: input.to_string(), reason }
}
