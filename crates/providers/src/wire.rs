use serde_json::Value;
use shared_errors::{DispatchPhase, Error, Result};
use shared_types::MAX_AVATAR_URL_BYTES;
use shared_types::repository_insights::CI_INSIGHT_MAX_NAME_BYTES;

use shared_types::text_safety::is_bidi_control;

pub const MAX_TEXT_BYTES: usize = 8_192;
const MAX_FILE_MODE_DIGITS: usize = 6;
const LABEL_COLOR_DIGITS: usize = 6;
pub const MAX_PROSE_BYTES: usize = 262_144;
pub const MAX_PATCH_BYTES: usize = 1_048_576;
pub const MAX_LIST_ITEMS: usize = 1_000;
pub const MAX_PATH_BYTES: usize = 4_096;
pub const MAX_PATH_SEGMENTS: usize = 64;
pub const MAX_REF_NAME_BYTES: usize = 512;
pub const MAX_TIMESTAMP_BYTES: usize = 64;

pub(crate) const REVIEW_HEAD_CHANGED: &str =
    "The pull request has new commits. Refresh it, check what you wrote and try again";
const SHORT_OID_LENGTH: usize = 40;
const LONG_OID_LENGTH: usize = 64;
const PARENT_SEGMENT: &str = "..";
const CURRENT_SEGMENT: &str = ".";
const REF_SEGMENT_LOCK_SUFFIX: &str = ".lock";
const REF_SEGMENT_PREFIX: &str = ".";
const REF_TRAILING_DOT: &str = ".";
const PATH_SEPARATOR: char = '/';
const WINDOWS_SEPARATOR: char = '\\';
const DRIVE_SEPARATOR: char = ':';
const REF_QUALIFIER: &str = "refs/";
const OPTION_PREFIX: char = '-';
const LINE_FEED: char = '\n';
const CARRIAGE_RETURN: char = '\r';
const TAB: char = '\t';

pub fn rejected(field: &str) -> Error {
    Error::Validation { reason: format!("provider response field '{field}' is invalid") }
}

pub(crate) fn review_head_changed() -> Error {
    Error::ReviewHeadChanged { reason: REVIEW_HEAD_CHANGED.into() }
}

pub(crate) fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

pub fn present<'a>(value: &'a Value, field: &str) -> Result<&'a Value> {
    value.get(field).ok_or_else(|| rejected(field))
}

pub fn object<'a>(value: &'a Value, field: &str) -> Result<&'a Value> {
    let nested = present(value, field)?;
    if nested.is_object() { Ok(nested) } else { Err(rejected(field)) }
}

pub fn optional_object<'a>(value: &'a Value, field: &str) -> Result<Option<&'a Value>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(nested) if nested.is_object() => Ok(Some(nested)),
        Some(_) => Err(rejected(field)),
    }
}

pub fn list<'a>(value: &'a Value, field: &str) -> Result<&'a Vec<Value>> {
    let items = present(value, field)?.as_array().ok_or_else(|| rejected(field))?;
    bounded_list(items, field)
}

pub fn root_list<'a>(value: &'a Value, field: &str) -> Result<&'a Vec<Value>> {
    let items = value.as_array().ok_or_else(|| rejected(field))?;
    bounded_list(items, field)
}

fn bounded_list<'a>(items: &'a Vec<Value>, field: &str) -> Result<&'a Vec<Value>> {
    if items.len() > MAX_LIST_ITEMS {
        return Err(rejected(field));
    }
    Ok(items)
}

pub fn text(value: &Value, field: &str) -> Result<String> {
    let raw = present(value, field)?.as_str().ok_or_else(|| rejected(field))?;
    bounded_text(raw, field)
}

pub fn bounded_text(raw: &str, field: &str) -> Result<String> {
    if raw.is_empty() || raw.len() > MAX_TEXT_BYTES || raw.chars().any(char::is_control) {
        return Err(rejected(field));
    }
    Ok(raw.to_owned())
}

pub fn label_color(color: &str) -> Option<String> {
    let digits = color.trim_start_matches('#');
    (digits.len() == LABEL_COLOR_DIGITS && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| format!("#{digits}"))
}

pub fn file_mode(raw: &str, field: &str) -> Result<String> {
    if raw.is_empty()
        || raw.len() > MAX_FILE_MODE_DIGITS
        || !raw.bytes().all(|byte| (b'0'..=b'7').contains(&byte))
    {
        return Err(rejected(field));
    }
    Ok(raw.to_owned())
}

pub fn optional_ci_name(value: &Value, field: &str) -> Result<Option<String>> {
    let Some(raw) = optional_raw(value, field)? else {
        return Ok(None);
    };
    let mut name = String::new();
    for character in raw.chars().filter(|c| !c.is_control() && !is_bidi_control(*c)) {
        if name.len() + character.len_utf8() > CI_INSIGHT_MAX_NAME_BYTES {
            break;
        }
        name.push(character);
    }
    Ok(Some(name).filter(|name| !name.is_empty()))
}

pub fn ci_name(value: &Value, field: &str) -> Result<String> {
    optional_ci_name(value, field)?.ok_or_else(|| rejected(field))
}

pub fn optional_text(value: &Value, field: &str) -> Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => bounded_text(raw, field).map(Some),
        Some(_) => Err(rejected(field)),
    }
}

pub fn optional_raw<'a>(value: &'a Value, field: &str) -> Result<Option<&'a str>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => Ok(Some(raw)),
        Some(_) => Err(rejected(field)),
    }
}

pub(crate) fn usable_picture_address(raw: &str) -> Option<String> {
    reqwest::Url::parse(raw)
        .ok()
        .filter(|url| url.scheme() == "https" && url.as_str().len() <= MAX_AVATAR_URL_BYTES)
        .map(String::from)
}

pub fn prose(value: &Value, field: &str) -> Result<String> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(raw)) => bounded_prose(raw, field, MAX_PROSE_BYTES),
        Some(_) => Err(rejected(field)),
    }
}

pub fn prose_str(raw: &str, field: &str) -> Result<String> {
    bounded_prose(raw, field, MAX_PROSE_BYTES)
}

pub fn patch_text(raw: &str, field: &str) -> Result<String> {
    bounded_prose(raw, field, MAX_PATCH_BYTES)
}

pub fn optional_patch(value: &Value, field: &str) -> Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => patch_text(raw, field).map(Some),
        Some(_) => Err(rejected(field)),
    }
}

pub(crate) fn bounded_prose(raw: &str, field: &str, limit: usize) -> Result<String> {
    let printable = raw.chars().all(|character| {
        !character.is_control()
            || character == LINE_FEED
            || character == CARRIAGE_RETURN
            || character == TAB
    });
    if raw.len() > limit || !printable {
        return Err(rejected(field));
    }
    Ok(raw.to_owned())
}

pub fn count(value: &Value, field: &str) -> Result<u64> {
    present(value, field)?.as_u64().ok_or_else(|| rejected(field))
}

pub fn optional_count(value: &Value, field: &str) -> Result<Option<u64>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(number) => number.as_u64().map(Some).ok_or_else(|| rejected(field)),
    }
}

pub fn flag(value: &Value, field: &str) -> Result<bool> {
    present(value, field)?.as_bool().ok_or_else(|| rejected(field))
}

pub fn optional_flag(value: &Value, field: &str) -> Result<Option<bool>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(state)) => Ok(Some(*state)),
        Some(_) => Err(rejected(field)),
    }
}

pub fn positive_number_field(raw: &str, field: &str) -> Result<String> {
    let parsed: u64 = raw.parse().map_err(|_| rejected(field))?;
    if parsed == 0 {
        return Err(rejected(field));
    }
    Ok(parsed.to_string())
}

pub fn commit_oid(raw: &str, field: &str) -> Result<String> {
    let accepted_length = raw.len() == SHORT_OID_LENGTH || raw.len() == LONG_OID_LENGTH;
    let hexadecimal =
        raw.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if !accepted_length || !hexadecimal {
        return Err(rejected(field));
    }
    Ok(raw.to_owned())
}

pub fn commit_oid_field(value: &Value, field: &str) -> Result<String> {
    let raw = present(value, field)?.as_str().ok_or_else(|| rejected(field))?;
    commit_oid(raw, field)
}

pub fn optional_commit_oid(value: &Value, field: &str) -> Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => commit_oid(raw, field).map(Some),
        Some(_) => Err(rejected(field)),
    }
}

pub fn repository_relative_path(raw: &str, field: &str) -> Result<String> {
    let structurally_valid = !raw.is_empty()
        && raw.len() <= MAX_PATH_BYTES
        && !raw.starts_with(PATH_SEPARATOR)
        && !raw.ends_with(PATH_SEPARATOR)
        && !raw.contains(WINDOWS_SEPARATOR)
        && !raw.contains(DRIVE_SEPARATOR)
        && !raw.chars().any(char::is_control);
    if !structurally_valid {
        return Err(rejected(field));
    }
    let segments: Vec<&str> = raw.split(PATH_SEPARATOR).collect();
    let traversal_free = segments.len() <= MAX_PATH_SEGMENTS
        && segments.iter().all(|segment| {
            !segment.is_empty() && *segment != PARENT_SEGMENT && *segment != CURRENT_SEGMENT
        });
    if !traversal_free {
        return Err(rejected(field));
    }
    Ok(raw.to_owned())
}

pub fn repository_relative_path_field(value: &Value, field: &str) -> Result<String> {
    let raw = present(value, field)?.as_str().ok_or_else(|| rejected(field))?;
    repository_relative_path(raw, field)
}

pub fn optional_repository_relative_path(value: &Value, field: &str) -> Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => repository_relative_path(raw, field).map(Some),
        Some(_) => Err(rejected(field)),
    }
}

pub fn ref_name(raw: &str, field: &str) -> Result<String> {
    let structurally_valid = !raw.is_empty()
        && raw.len() <= MAX_REF_NAME_BYTES
        && !raw.starts_with(OPTION_PREFIX)
        && !raw.starts_with(PATH_SEPARATOR)
        && !raw.ends_with(PATH_SEPARATOR)
        && !raw.starts_with(REF_QUALIFIER)
        && !raw.contains(PARENT_SEGMENT)
        && !raw.ends_with(REF_TRAILING_DOT)
        && !raw.contains(WINDOWS_SEPARATOR)
        && !raw.chars().any(|character| character.is_control() || character.is_whitespace())
        && !raw
            .chars()
            .any(|character| matches!(character, '~' | '^' | ':' | '?' | '*' | '[' | '@'));
    if !structurally_valid {
        return Err(rejected(field));
    }
    let valid_segments = raw.split(PATH_SEPARATOR).all(|segment| {
        !segment.is_empty()
            && !segment.starts_with(REF_SEGMENT_PREFIX)
            && !segment.ends_with(REF_SEGMENT_LOCK_SUFFIX)
    });
    if !valid_segments {
        return Err(rejected(field));
    }
    Ok(raw.to_owned())
}

pub struct OutgoingChangeRequest {
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    pub body: String,
}

impl OutgoingChangeRequest {
    pub fn new(
        source_branch: &str,
        target_branch: &str,
        title: &str,
        body: &str,
        body_field: &str,
    ) -> Result<Self> {
        let pre_send = |error: Error| error.with_dispatch_phase(DispatchPhase::PreSend);
        Ok(Self {
            source_branch: ref_name(source_branch, "source_branch").map_err(pre_send)?,
            target_branch: ref_name(target_branch, "target_branch").map_err(pre_send)?,
            title: prose_str(title, "title").map_err(pre_send)?,
            body: prose_str(body, body_field).map_err(pre_send)?,
        })
    }
}

pub fn ref_name_field(value: &Value, field: &str) -> Result<String> {
    let raw = present(value, field)?.as_str().ok_or_else(|| rejected(field))?;
    ref_name(raw, field)
}

pub fn optional_https_url(value: &Value, field: &str) -> Result<Option<String>> {
    let Some(raw) = optional_text(value, field)? else {
        return Ok(None);
    };
    let url = reqwest::Url::parse(&raw).map_err(|_| rejected(field))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(rejected(field));
    }
    Ok(Some(url.to_string()))
}
