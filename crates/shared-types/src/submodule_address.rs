use shared_errors::{Error, Result};

use crate::remote_clone::{CloneUrl, MAX_CLONE_URL_BYTES};

const RELATIVE_PREFIXES: [&str; 2] = [CURRENT_PREFIX, PARENT_PREFIX];
const CURRENT_PREFIX: &str = "./";
const PARENT_PREFIX: &str = "../";
const CURRENT_SEGMENT: &str = ".";
const PARENT_SEGMENT: &str = "..";
const SEPARATOR: char = '/';
const SCHEME_SEPARATOR: &str = "://";
const HOST_SEPARATOR: char = ':';
const USERINFO_SEPARATOR: char = '@';
const BACKSLASH: char = '\\';
const QUERY_SEPARATOR: char = '?';
const OPTION_PREFIX: char = '-';
const BRACKET_OPEN: char = '[';
const BRACKET_CLOSE: char = ']';
const HTTP_SCHEMES: [&str; 2] = ["http", "https"];

pub const NO_REMOTE_FOR_RELATIVE_ADDRESS: &str = "this address is relative and no usable \
     remote resolves it; set the upstream of the branch or enter the full address";
pub const RELATIVE_ADDRESS_CLIMBS: &str =
    "this relative address climbs above the address of the remote";
pub const RELATIVE_ADDRESS_INVALID: &str = "this relative address is not valid";

pub fn is_relative_address(address: &str) -> bool {
    RELATIVE_PREFIXES.iter().any(|prefix| address.starts_with(prefix))
}

pub fn address_without_secrets(address: &str) -> String {
    let Some((scheme, rest)) = address.split_once(SCHEME_SEPARATOR) else {
        return address.to_owned();
    };
    let rest = match rest.split_once(QUERY_SEPARATOR) {
        Some((kept, _)) => kept,
        None => rest,
    };
    let (authority, path) = match rest.find(SEPARATOR) {
        Some(boundary) => rest.split_at(boundary),
        None => (rest, ""),
    };
    let Some((userinfo, host)) = authority.rsplit_once(USERINFO_SEPARATOR) else {
        return format!("{scheme}{SCHEME_SEPARATOR}{rest}");
    };
    let web = HTTP_SCHEMES.iter().any(|web| scheme.eq_ignore_ascii_case(web));
    match userinfo.split_once(HOST_SEPARATOR) {
        _ if web => format!("{scheme}{SCHEME_SEPARATOR}{host}{path}"),
        Some((user, _)) => format!("{scheme}{SCHEME_SEPARATOR}{user}@{host}{path}"),
        None => format!("{scheme}{SCHEME_SEPARATOR}{rest}"),
    }
}

pub fn resolve_address(base: Option<&str>, written: &str) -> Result<CloneUrl> {
    CloneUrl::try_from(resolve_recorded(base, written)?)
}

pub fn resolve_recorded(base: Option<&str>, written: &str) -> Result<String> {
    if !is_relative_address(written) {
        return Ok(written.to_owned());
    }
    if written.contains(BACKSLASH) || written.chars().any(char::is_control) {
        return Err(refused(RELATIVE_ADDRESS_INVALID));
    }
    let base = base.ok_or_else(|| refused(NO_REMOTE_FOR_RELATIVE_ADDRESS))?;
    let (root, path) = split_base(base)?;
    let mut segments: Vec<&str> = path.split(SEPARATOR).filter(|part| !part.is_empty()).collect();
    let mut tail = written;
    loop {
        if let Some(rest) = tail.strip_prefix(CURRENT_PREFIX) {
            tail = rest;
        } else if let Some(rest) = tail.strip_prefix(PARENT_PREFIX) {
            segments.pop().ok_or_else(|| refused(RELATIVE_ADDRESS_CLIMBS))?;
            tail = rest;
        } else {
            break;
        }
    }
    let tail = tail.trim_end_matches(SEPARATOR);
    if !tail.is_empty() {
        for part in tail.split(SEPARATOR) {
            if part.is_empty() || part == CURRENT_SEGMENT || part == PARENT_SEGMENT {
                return Err(refused(RELATIVE_ADDRESS_INVALID));
            }
            segments.push(part);
        }
    }
    if segments.is_empty() {
        return Err(refused(RELATIVE_ADDRESS_CLIMBS));
    }
    let resolved = format!("{root}{}", segments.join("/"));
    if resolved.len() > MAX_CLONE_URL_BYTES
        || resolved.starts_with(OPTION_PREFIX)
        || resolved.chars().any(char::is_control)
    {
        return Err(refused(RELATIVE_ADDRESS_INVALID));
    }
    Ok(resolved)
}

fn split_base(base: &str) -> Result<(String, &str)> {
    if let Some(path) = base.strip_prefix(SEPARATOR) {
        return Ok((SEPARATOR.to_string(), path));
    }
    if let Some((scheme, rest)) = base.split_once(SCHEME_SEPARATOR) {
        let (authority, path) =
            rest.split_once(SEPARATOR).ok_or_else(|| refused(RELATIVE_ADDRESS_CLIMBS))?;
        return Ok((format!("{scheme}{SCHEME_SEPARATOR}{authority}/"), path));
    }
    let bracketed = match (base.find(BRACKET_OPEN), base.find(BRACKET_CLOSE)) {
        (Some(open), Some(close))
            if open < close && !base[..open].contains([HOST_SEPARATOR, SEPARATOR]) =>
        {
            close
        }
        _ => 0,
    };
    let (address, rest) = base.split_at(bracketed);
    let (tail, path) =
        rest.split_once(HOST_SEPARATOR).ok_or_else(|| refused(RELATIVE_ADDRESS_INVALID))?;
    let host = format!("{address}{tail}");
    match path.strip_prefix(SEPARATOR) {
        Some(path) => Ok((format!("{host}:/"), path)),
        None => Ok((format!("{host}:"), path)),
    }
}

fn refused(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
