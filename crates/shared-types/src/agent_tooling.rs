use crate::repository_configuration::{McpServerDefinition, McpServerTransport};
use crate::{AccountId, AccountToolKind, AgentRunId};
use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize};
use shared_errors::{AgentToolingRejection, Error, Result};
use std::io::{self, Write};
use std::time::Duration;

pub const MAX_TOOL_IDENTIFIER_BYTES: usize = 128;
pub const MAX_CLI_SESSION_ID_BYTES: usize = 256;
pub const MAX_MODEL_FIELD_BYTES: usize = 256;
pub const MAX_REPOSITORY_IDENTITY_BYTES: usize = 4096;
pub const MAX_TOOL_PAYLOAD_BYTES: usize = 65_536;
pub const MAX_TOOL_CALL_ELAPSED_MS: u64 = 86_400_000;
pub const TOOL_CALL_WAIT: Duration = Duration::from_secs(600);
pub const AGENT_CLI_TOOL_TIMEOUT: Duration = Duration::from_secs(720);
pub const TOOL_DIGEST_HEX_BYTES: usize = 64;
pub const MAX_ROLE_TOOLS: usize = 7;
pub const MAX_TOOL_PATH_BYTES: usize = 4096;
pub const MAX_TOOL_TEXT_BYTES: usize = 4096;
pub const MAX_TOOL_PATCH_BYTES: usize = MAX_TOOL_PAYLOAD_BYTES - MAX_TOOL_TEXT_BYTES;
pub const SHA1_OID_HEX_BYTES: usize = 40;
pub const SHA256_OID_HEX_BYTES: usize = 64;
pub const MAX_PROPOSAL_DRAFT_REF_BYTES: usize = 256;
pub const MAX_RETRIEVAL_TEXT_BYTES: usize = MAX_TOOL_PATCH_BYTES;
pub(crate) const CREDENTIAL_MARKERS: &[&str] = &[
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "APIKEY",
    "PRIVATEKEY",
    "CREDENTIAL",
    "AUTH",
    "COOKIE",
    "SESSION",
    "THREADID",
    "BEARER",
];
const CREDENTIAL_FLAG_MARKERS: &[&str] =
    &["AUTHORIZATION", "PASSPHRASE", "PAT", "JWT", "CERT", "PEM"];
const CREDENTIAL_SHORT_FLAGS: &[u8] = b"t";
const CREDENTIAL_SHORT_FLAG_BYTES: usize = "-t".len();
const AUTHORITY_KEY: &str = "AUTHORITY";
const JSON_ESCAPE_HEX_DIGITS: usize = 4;
const HEX_ESCAPE_DIGITS: usize = 2;
const JSON_UNICODE_ESCAPE_BYTES: usize = r"\u0000".len();
const HEX_ESCAPE_BYTES: usize = r"\x00".len();
const LONG_ESCAPE_DIGITS: usize = 8;
const LONG_ESCAPE_BYTES: usize = r"\U00000000".len();
const BRACED_ESCAPE_MAX_DIGITS: usize = 6;
const BRACED_ESCAPE_PREFIX: &str = r"\u{";
const OCTAL_ESCAPE_DIGITS: usize = 3;
const OCTAL_ESCAPE_BYTES: usize = r"\000".len();
const OCTAL_ESCAPE_RADIX: u32 = 8;
const ESCAPE_PREFIX_BYTES: usize = 2;
const JSON_ESCAPE_RADIX: u32 = 16;
const UTF16_HIGH_SURROGATE_START: u32 = 0xd800;
const UTF16_LOW_SURROGATE_START: u32 = 0xdc00;
const UTF16_SURROGATE_END: u32 = 0xe000;
const UTF16_SURROGATE_BITS: u32 = 10;
const UTF16_SUPPLEMENTARY_START: u32 = 0x10000;
pub const TOOL_TEXT_REDACTION: &str = "[redacted]";

fn invalid(field: &'static str) -> Error {
    Error::Validation { reason: format!("invalid agent tooling {field}") }
}

fn valid_identifier(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentProposalDraftRef(String);

impl AgentProposalDraftRef {
    pub fn new(value: String) -> Result<Self> {
        Self::try_from(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AgentProposalDraftRef {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if value.is_empty()
            || value.len() > MAX_PROPOSAL_DRAFT_REF_BYTES
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(invalid("proposal draft reference"));
        }
        Ok(Self(value))
    }
}

impl From<AgentProposalDraftRef> for String {
    fn from(value: AgentProposalDraftRef) -> Self {
        value.0
    }
}

fn valid_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

fn valid_digest(value: &str) -> bool {
    value.len() == TOOL_DIGEST_HEX_BYTES
        && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn de_checked_text<'de, D: Deserializer<'de>>(
    deserializer: D,
    check: fn(&str) -> bool,
    expectation: &'static str,
) -> std::result::Result<String, D::Error> {
    struct TextVisitor {
        check: fn(&str) -> bool,
        expectation: &'static str,
    }

    impl<'de> serde::de::Visitor<'de> for TextVisitor {
        type Value = String;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str(self.expectation)
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> std::result::Result<String, E> {
            if !(self.check)(value) {
                return Err(E::custom(self.expectation));
            }
            Ok(value.to_owned())
        }

        fn visit_borrowed_str<E: serde::de::Error>(
            self,
            value: &'de str,
        ) -> std::result::Result<String, E> {
            self.visit_str(value)
        }
    }

    deserializer.deserialize_str(TextVisitor { check, expectation })
}

fn de_identifier<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    de_checked_text(
        deserializer,
        |value| valid_identifier(value, MAX_TOOL_IDENTIFIER_BYTES),
        "invalid tooling identifier",
    )
}

fn de_repository_identity<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    de_checked_text(
        deserializer,
        |value| valid_text(value, MAX_REPOSITORY_IDENTITY_BYTES),
        "invalid repository identity",
    )
}

fn de_model_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    de_checked_text(
        deserializer,
        |value| valid_text(value, MAX_MODEL_FIELD_BYTES),
        "invalid model field",
    )
}

fn de_digest<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<String, D::Error> {
    de_checked_text(deserializer, valid_digest, "invalid SHA-256 digest")
}

fn de_optional_digest<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error> {
    struct OptionalDigestVisitor;

    impl<'de> serde::de::Visitor<'de> for OptionalDigestVisitor {
        type Value = Option<String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("optional SHA-256 digest")
        }

        fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D: Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> std::result::Result<Self::Value, D::Error> {
            de_digest(deserializer).map(Some)
        }
    }

    deserializer.deserialize_option(OptionalDigestVisitor)
}

fn de_fence<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<u64, D::Error> {
    let value = u64::deserialize(deserializer)?;
    if value == 0 {
        return Err(D::Error::custom("zero run fence"));
    }
    Ok(value)
}

fn de_sequence<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<u64, D::Error> {
    let value = u64::deserialize(deserializer)?;
    if value == 0 {
        return Err(D::Error::custom("zero tool sequence"));
    }
    Ok(value)
}

fn de_timestamp<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<i64, D::Error> {
    let value = i64::deserialize(deserializer)?;
    if value <= 0 {
        return Err(D::Error::custom("invalid timestamp"));
    }
    Ok(value)
}

fn de_elapsed<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<u64, D::Error> {
    let value = u64::deserialize(deserializer)?;
    if value > MAX_TOOL_CALL_ELAPSED_MS {
        return Err(D::Error::custom("tool call duration too large"));
    }
    Ok(value)
}

fn role_tools(role: AgentRole) -> &'static [GitVaneTool] {
    use GitVaneTool::{
        BlobRead, CodeGrep, CodeSearch, CodeTree, CommitDiff, CommitProposal, ConflictProposal,
        RepositoryStatus, ReviewSuggestionDraft, TeamDocumentEdge,
    };
    match role {
        AgentRole::Author => &[RepositoryStatus, CommitDiff, CommitProposal, TeamDocumentEdge],
        AgentRole::Reviewer => &[
            RepositoryStatus,
            CommitDiff,
            ReviewSuggestionDraft,
            CodeGrep,
            CodeTree,
            BlobRead,
            CodeSearch,
        ],
        AgentRole::Conflict => &[RepositoryStatus, CommitDiff, ConflictProposal],
    }
}

fn de_tools<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<GitVaneTool>, D::Error> {
    struct ToolListVisitor;

    impl<'de> serde::de::Visitor<'de> for ToolListVisitor {
        type Value = Vec<GitVaneTool>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("bounded tool set")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut sequence: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut tools = Vec::new();
            while let Some(tool) = sequence.next_element::<GitVaneTool>()? {
                if tools.len() == MAX_ROLE_TOOLS || tools.contains(&tool) {
                    return Err(A::Error::custom("invalid tool set"));
                }
                tools.push(tool);
            }
            if mixes_retrieval_with_document_edge(&tools) {
                return Err(A::Error::custom("retrieval cannot coexist with team document edge"));
            }
            Ok(tools)
        }
    }

    deserializer.deserialize_seq(ToolListVisitor)
}

impl GitVaneTool {
    pub const fn is_retrieval(self) -> bool {
        matches!(self, Self::CodeGrep | Self::CodeTree | Self::BlobRead | Self::CodeSearch)
    }
}

fn mixes_retrieval_with_document_edge(tools: &[GitVaneTool]) -> bool {
    tools.contains(&GitVaneTool::TeamDocumentEdge) && tools.iter().any(|tool| tool.is_retrieval())
}

fn valid_tool_list(tools: &[GitVaneTool]) -> bool {
    tools.len() <= MAX_ROLE_TOOLS
        && tools.iter().enumerate().all(|(index, tool)| !tools[..index].contains(tool))
}

fn valid_tool_path(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOOL_PATH_BYTES
        && !value.starts_with('/')
        && !value.contains('\\')
        && !value.chars().any(char::is_control)
        && value.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn normalized_credential_name(value: &str) -> String {
    value
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|byte| char::from(byte.to_ascii_uppercase()))
        .collect()
}

pub fn is_tool_credential_key(value: &str) -> bool {
    let mut current = value.to_owned();
    loop {
        if literal_credential_key(&current) {
            return true;
        }
        if !current.contains('\\') {
            return false;
        }
        let decoded = decoded_view(&current).0;
        if decoded == current {
            return false;
        }
        current = decoded;
    }
}

fn literal_credential_key(value: &str) -> bool {
    let normalized = normalized_credential_name(value);
    if normalized == AUTHORITY_KEY {
        return false;
    }
    CREDENTIAL_MARKERS.iter().any(|marker| normalized.contains(*marker))
}

pub fn is_cli_session_key(value: &str) -> bool {
    matches!(
        normalized_credential_name(value).as_str(),
        "SESSIONID" | "THREADID" | "CONVERSATIONID"
    )
}

pub(crate) fn is_credential_flag(value: &str) -> bool {
    credential_flag_matches(value, true)
}

fn credential_flag_matches(value: &str, allow_attached_short: bool) -> bool {
    let token = value.trim_matches(['\'', '"', '`']);
    let name = token.split_once([':', '=']).map_or(token, |(name, _)| name);
    let name = name.trim_matches(['\'', '"', '`']);
    let (flag, short) = if let Some(flag) = name.strip_prefix("--") {
        (flag, false)
    } else if let Some(flag) = name.strip_prefix('-') {
        (flag, true)
    } else {
        return false;
    };
    if (short && allow_attached_short || flag.len() == 1)
        && flag
            .bytes()
            .next()
            .is_some_and(|byte| CREDENTIAL_SHORT_FLAGS.contains(&byte.to_ascii_lowercase()))
    {
        return true;
    }
    let normalized = normalized_credential_name(flag);
    if CREDENTIAL_MARKERS
        .iter()
        .chain(CREDENTIAL_FLAG_MARKERS.iter())
        .any(|marker| normalized.ends_with(*marker))
    {
        return true;
    }
    flag.split(|ch: char| !ch.is_ascii_alphanumeric()).any(|part| {
        CREDENTIAL_MARKERS
            .iter()
            .chain(CREDENTIAL_FLAG_MARKERS.iter())
            .any(|marker| part.eq_ignore_ascii_case(marker))
    })
}

fn whitespace_tokens(value: &str) -> impl Iterator<Item = (usize, &str)> {
    value
        .split_inclusive(char::is_whitespace)
        .scan(0, |offset, piece| {
            let start = *offset;
            *offset += piece.len();
            Some((start, piece.trim_end_matches(char::is_whitespace)))
        })
        .filter(|(_, token)| !token.is_empty())
}

fn credential_key_cut(key: &str) -> Option<usize> {
    let mut unflagged = String::new();
    for (offset, token) in whitespace_tokens(key) {
        let name = token.trim_start_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-');
        if name.starts_with('-') {
            if is_credential_flag(name) {
                return Some(offset);
            }
        } else {
            if is_tool_credential_key(token) {
                return Some(offset);
            }
            unflagged.push_str(token);
        }
    }
    is_tool_credential_key(&unflagged)
        .then_some(key.len() - key.trim_start().len())
        .or_else(|| credential_flag_cut(key, false))
}

fn credential_assignment_cut(line: &str) -> Option<usize> {
    let mut key_start = 0;
    for (index, ch) in line.char_indices() {
        match ch {
            ',' | '{' | '}' => key_start = index + ch.len_utf8(),
            ':' | '=' => {
                if let Some(cut) = credential_key_cut(&line[key_start..index]) {
                    return Some(key_start + cut);
                }
                key_start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    None
}

fn credential_flag_start(previous: Option<char>, ch: char, require_boundary: bool) -> bool {
    ch == '-'
        && previous != Some('-')
        && (!require_boundary
            || previous.is_none_or(|previous| {
                !previous.is_alphanumeric() && !matches!(previous, '_' | '.' | '/' | '\\')
            }))
}

fn credential_flag_cut(line: &str, require_boundary: bool) -> Option<usize> {
    whitespace_tokens(line).find_map(|(offset, token)| {
        let mut previous = None;
        let starts: Vec<usize> = token
            .char_indices()
            .filter(|&(_, ch)| {
                let start = credential_flag_start(previous, ch, require_boundary);
                previous = Some(ch);
                start
            })
            .map(|(index, _)| index)
            .collect();
        let ends = starts.iter().skip(1).copied().chain(std::iter::once(token.len()));
        starts
            .iter()
            .zip(ends)
            .find(|&(&start, end)| {
                let allow_attached_short =
                    token[..start].chars().next_back().is_none_or(|ch| !ch.is_alphanumeric());
                credential_flag_matches(&token[start..end], allow_attached_short)
            })
            .map(|(&start, _)| offset + start)
    })
}

fn credential_text_cut(line: &str) -> Option<usize> {
    match (credential_assignment_cut(line), credential_flag_cut(line, true)) {
        (Some(assignment), Some(flag)) => Some(assignment.min(flag)),
        (assignment, flag) => assignment.or(flag),
    }
}

fn escape_value(digits: &str, radix: u32) -> Option<u32> {
    digits.chars().try_fold(0, |value, digit| Some(value * radix + digit.to_digit(radix)?))
}

fn hex_value(digits: &str) -> Option<u32> {
    escape_value(digits, JSON_ESCAPE_RADIX)
}

fn braced_escape(text: &str) -> Option<(char, usize)> {
    let (digits, _) = text.strip_prefix(BRACED_ESCAPE_PREFIX)?.split_once('}')?;
    if digits.is_empty() || digits.len() > BRACED_ESCAPE_MAX_DIGITS {
        return None;
    }
    let consumed = BRACED_ESCAPE_PREFIX.len() + digits.len() + '}'.len_utf8();
    char::from_u32(hex_value(digits)?).map(|character| (character, consumed))
}

fn json_text_code_unit(text: &str) -> Option<u32> {
    hex_value(text.strip_prefix(r"\u")?.get(..JSON_ESCAPE_HEX_DIGITS)?)
}

fn json_text_escape(text: &str) -> Option<(char, usize)> {
    let escaped = text.strip_prefix('\\')?.chars().next()?;
    let character = match escaped {
        '"' | '\\' | '/' => escaped,
        'b' => '\u{0008}',
        'f' => '\u{000c}',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'x' => {
            let value = hex_value(text.get(ESCAPE_PREFIX_BYTES..)?.get(..HEX_ESCAPE_DIGITS)?)?;
            return char::from_u32(value).map(|character| (character, HEX_ESCAPE_BYTES));
        }
        'U' => {
            let value = hex_value(text.get(ESCAPE_PREFIX_BYTES..)?.get(..LONG_ESCAPE_DIGITS)?)?;
            return char::from_u32(value).map(|character| (character, LONG_ESCAPE_BYTES));
        }
        '0'..='7' => {
            let digits = text.get('\\'.len_utf8()..)?.get(..OCTAL_ESCAPE_DIGITS)?;
            let value = escape_value(digits, OCTAL_ESCAPE_RADIX)?;
            return char::from_u32(value).map(|character| (character, OCTAL_ESCAPE_BYTES));
        }
        'u' if text.starts_with(BRACED_ESCAPE_PREFIX) => return braced_escape(text),
        'u' => {
            let first = json_text_code_unit(text)?;
            let (scalar, consumed) =
                if (UTF16_HIGH_SURROGATE_START..UTF16_LOW_SURROGATE_START).contains(&first) {
                    let second = json_text_code_unit(&text[JSON_UNICODE_ESCAPE_BYTES..])?;
                    if !(UTF16_LOW_SURROGATE_START..UTF16_SURROGATE_END).contains(&second) {
                        return None;
                    }
                    (
                        UTF16_SUPPLEMENTARY_START
                            + ((first - UTF16_HIGH_SURROGATE_START) << UTF16_SURROGATE_BITS)
                            + second
                            - UTF16_LOW_SURROGATE_START,
                        JSON_UNICODE_ESCAPE_BYTES + JSON_UNICODE_ESCAPE_BYTES,
                    )
                } else {
                    (first, JSON_UNICODE_ESCAPE_BYTES)
                };
            return char::from_u32(scalar).map(|character| (character, consumed));
        }
        _ => return None,
    };
    Some((character, '\\'.len_utf8() + escaped.len_utf8()))
}

fn decoded_view(line: &str) -> (String, Vec<usize>) {
    let mut view = String::with_capacity(line.len());
    let mut source_offsets = Vec::with_capacity(line.len());
    let mut consumed = 0;
    for (offset, character) in line.char_indices() {
        if offset < consumed {
            continue;
        }
        let run = line[offset..].len() - line[offset..].trim_start_matches('\\').len();
        let (decoded, length) = if run == 0 {
            (character, character.len_utf8())
        } else {
            let last = offset + run - '\\'.len_utf8();
            match json_text_escape(&line[last..]) {
                Some((decoded, length)) => (decoded, run - '\\'.len_utf8() + length),
                None => ('\\', run),
            }
        };
        view.push(decoded);
        source_offsets.resize(view.len(), offset);
        consumed = offset + length;
    }
    (view, source_offsets)
}

pub fn tool_text_credential_cut(line: &str) -> Option<usize> {
    let literal_cut = credential_text_cut(line);
    if !line.contains('\\') {
        return literal_cut;
    }
    let (view, source_offsets) = decoded_view(line);
    let decoded_cut = credential_text_cut(&view).map(|cut| source_offsets[cut]);
    match (literal_cut, decoded_cut) {
        (Some(literal), Some(decoded)) => Some(literal.min(decoded)),
        (literal, decoded) => literal.or(decoded),
    }
}

pub fn redact_tool_text_credentials(line: &str) -> String {
    match tool_text_credential_cut(line) {
        Some(cut) => format!("{}{TOOL_TEXT_REDACTION}", &line[..cut]),
        None => line.to_owned(),
    }
}

#[derive(Clone, Default)]
pub struct ToolTextCredentialPrefix {
    literal: CredentialPrefix,
    line_started: bool,
}

#[derive(Clone, Default)]
struct CredentialPrefix {
    pending: String,
    sensitive: bool,
}

impl CredentialPrefix {
    fn observe(&mut self, character: char) {
        if self.sensitive || !(character.is_ascii_alphanumeric() || character == '-') {
            return;
        }
        let capacity = CREDENTIAL_MARKERS
            .iter()
            .chain(CREDENTIAL_FLAG_MARKERS.iter())
            .map(|marker| marker.len())
            .fold(0, usize::max)
            + "--".len();
        if self.pending.len() == capacity
            && self.pending.chars().all(|pending| pending == character)
        {
            return;
        }
        self.pending.push(character);
        if self.pending.len() > capacity {
            self.pending.remove(0);
        }
        let normalized: String = self
            .pending
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|byte| char::from(byte.to_ascii_uppercase()))
            .collect();
        let marker = CREDENTIAL_MARKERS
            .iter()
            .chain(CREDENTIAL_FLAG_MARKERS.iter())
            .any(|marker| normalized.contains(*marker));
        let short_flag = self.pending.as_bytes().windows(CREDENTIAL_SHORT_FLAG_BYTES).any(|pair| {
            pair[0] == b'-' && CREDENTIAL_SHORT_FLAGS.contains(&pair[1].to_ascii_lowercase())
        });
        if marker || short_flag {
            self.sensitive = tool_text_credential_cut(&format!("{}=", self.pending)).is_some();
        }
    }
}

impl ToolTextCredentialPrefix {
    pub fn observe(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == b'\n' {
                *self = Self::default();
            } else {
                self.line_started = true;
                if byte == b'\\' {
                    self.literal.sensitive = true;
                } else {
                    self.literal.observe(char::from(byte));
                }
            }
        }
    }

    pub fn has_partial_line(&self) -> bool {
        self.line_started
    }

    pub fn sensitive(&self, remainder: &[u8]) -> bool {
        if !self.has_partial_line() {
            return false;
        }
        let mut probe = self.clone();
        let end = remainder.iter().take_while(|byte| **byte != b'\n').count();
        probe.observe(&remainder[..end]);
        probe.literal.sensitive
    }
}

pub(crate) fn contains_credential_assignment(value: &str) -> bool {
    value.split('\n').any(|line| credential_assignment_cut(line).is_some())
}

fn valid_tool_json(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(object) => object.iter().all(|(key, value)| {
            if is_tool_credential_key(key) {
                value.as_str() == Some(TOOL_TEXT_REDACTION)
            } else {
                valid_tool_json(value)
            }
        }),
        serde_json::Value::Array(values) => values.iter().all(valid_tool_json),
        serde_json::Value::String(text) => {
            text.split('\n').all(|line| tool_text_credential_cut(line).is_none())
        }
        _ => true,
    }
}

fn valid_tool_text_record(line: &str) -> bool {
    match serde_json::from_str::<serde_json::Value>(line) {
        Ok(value) => valid_tool_json(&value),
        Err(_) => tool_text_credential_cut(line).is_none(),
    }
}

pub(crate) fn valid_tool_text(value: &str, max_bytes: usize, allow_empty: bool) -> bool {
    (allow_empty && value.is_empty() || !value.trim().is_empty())
        && value.len() <= max_bytes
        && !value.chars().any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
        && value.split('\n').all(valid_tool_text_record)
}

pub(crate) fn valid_tool_oid(value: &str) -> bool {
    matches!(value.len(), SHA1_OID_HEX_BYTES | SHA256_OID_HEX_BYTES)
        && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

macro_rules! tool_string {
    ($name:ident, $check:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: String) -> Result<Self> {
                Self::try_from(value)
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = Error;

            fn try_from(value: String) -> Result<Self> {
                if !($check)(&value) {
                    return Err(invalid(stringify!($name)));
                }
                Ok(Self(value))
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error> {
                struct TextVisitor;

                impl<'de> serde::de::Visitor<'de> for TextVisitor {
                    type Value = $name;

                    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                        formatter.write_str(stringify!($name))
                    }

                    fn visit_str<E: serde::de::Error>(
                        self,
                        value: &str,
                    ) -> std::result::Result<Self::Value, E> {
                        if !($check)(value) {
                            return Err(E::custom(concat!("invalid ", stringify!($name))));
                        }
                        Ok($name(value.to_owned()))
                    }

                    fn visit_borrowed_str<E: serde::de::Error>(
                        self,
                        value: &'de str,
                    ) -> std::result::Result<Self::Value, E> {
                        self.visit_str(value)
                    }
                }

                deserializer.deserialize_str(TextVisitor)
            }
        }
    };
}

tool_string!(ToolPath, valid_tool_path);
tool_string!(ToolOid, valid_tool_oid);
tool_string!(ToolText, |value| valid_tool_text(value, MAX_TOOL_TEXT_BYTES, false));
tool_string!(ToolPatch, |value| valid_tool_text(value, MAX_TOOL_PATCH_BYTES, false));
tool_string!(ToolIdentifier, |value| valid_identifier(value, MAX_TOOL_IDENTIFIER_BYTES));
tool_string!(ModelField, |value| valid_text(value, MAX_MODEL_FIELD_BYTES));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRole {
    Author,
    Reviewer,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitVaneTool {
    RepositoryStatus,
    CommitDiff,
    ReviewSuggestionDraft,
    CommitProposal,
    ConflictProposal,
    TeamDocumentEdge,
    CodeGrep,
    CodeTree,
    BlobRead,
    CodeSearch,
}

impl GitVaneTool {
    pub const ALL: [Self; 10] = [
        Self::RepositoryStatus,
        Self::CommitDiff,
        Self::ReviewSuggestionDraft,
        Self::CommitProposal,
        Self::ConflictProposal,
        Self::TeamDocumentEdge,
        Self::CodeGrep,
        Self::CodeTree,
        Self::BlobRead,
        Self::CodeSearch,
    ];

    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::RepositoryStatus => "repository_status",
            Self::CommitDiff => "commit_diff",
            Self::ReviewSuggestionDraft => "review_suggestion_draft",
            Self::CommitProposal => "commit_proposal",
            Self::ConflictProposal => "conflict_proposal",
            Self::TeamDocumentEdge => "team_document_edge",
            Self::CodeGrep => "code_grep",
            Self::CodeTree => "code_tree",
            Self::BlobRead => "blob_read",
            Self::CodeSearch => "code_search",
        }
    }

    pub fn from_wire_name(value: &str) -> Option<Self> {
        match value {
            "repository_status" => Some(Self::RepositoryStatus),
            "commit_diff" => Some(Self::CommitDiff),
            "review_suggestion_draft" => Some(Self::ReviewSuggestionDraft),
            "commit_proposal" => Some(Self::CommitProposal),
            "conflict_proposal" => Some(Self::ConflictProposal),
            "team_document_edge" => Some(Self::TeamDocumentEdge),
            "code_grep" => Some(Self::CodeGrep),
            "code_tree" => Some(Self::CodeTree),
            "blob_read" => Some(Self::BlobRead),
            "code_search" => Some(Self::CodeSearch),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolApprovalScope {
    #[default]
    PerRun,
    PerRepository,
    Global,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolApproval {
    scope: ToolApprovalScope,
    run_id: Option<AgentRunId>,
    repository_identity: Option<String>,
    configuration_digest: String,
    tool: GitVaneTool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireToolApproval {
    scope: ToolApprovalScope,
    run_id: Option<AgentRunId>,
    repository_identity: Option<String>,
    configuration_digest: String,
    tool: GitVaneTool,
}

impl<'de> Deserialize<'de> for ToolApproval {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let wire = WireToolApproval::deserialize(deserializer)?;
        Self::new(
            wire.scope,
            wire.run_id,
            wire.repository_identity,
            wire.configuration_digest,
            wire.tool,
        )
        .map_err(D::Error::custom)
    }
}

impl ToolApproval {
    pub fn validate_lookup(repository_identity: &str, configuration_digest: &str) -> Result<()> {
        if !valid_text(repository_identity, MAX_REPOSITORY_IDENTITY_BYTES)
            || !valid_digest(configuration_digest)
        {
            return Err(invalid("tool approval lookup"));
        }
        Ok(())
    }

    pub fn new(
        scope: ToolApprovalScope,
        run_id: Option<AgentRunId>,
        repository_identity: Option<String>,
        configuration_digest: String,
        tool: GitVaneTool,
    ) -> Result<Self> {
        let valid_scope = match scope {
            ToolApprovalScope::Global => run_id.is_none() && repository_identity.is_none(),
            ToolApprovalScope::PerRepository => run_id.is_none() && repository_identity.is_some(),
            ToolApprovalScope::PerRun => run_id.is_some() && repository_identity.is_some(),
        };
        if !valid_scope
            || !valid_digest(&configuration_digest)
            || repository_identity
                .as_deref()
                .is_some_and(|value| !valid_text(value, MAX_REPOSITORY_IDENTITY_BYTES))
        {
            return Err(invalid("tool approval"));
        }
        Ok(Self { scope, run_id, repository_identity, configuration_digest, tool })
    }

    pub fn scope(&self) -> ToolApprovalScope {
        self.scope
    }

    pub fn run_id(&self) -> Option<AgentRunId> {
        self.run_id
    }

    pub fn repository_identity(&self) -> Option<&str> {
        self.repository_identity.as_deref()
    }

    pub fn configuration_digest(&self) -> &str {
        &self.configuration_digest
    }

    pub fn tool(&self) -> GitVaneTool {
        self.tool
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoleToolTemplate {
    role: AgentRole,
    tools: Vec<GitVaneTool>,
}

impl RoleToolTemplate {
    pub fn new(role: AgentRole) -> Self {
        Self { role, tools: role_tools(role).to_vec() }
    }

    pub fn tools(&self) -> &[GitVaneTool] {
        &self.tools
    }

    pub fn role(&self) -> AgentRole {
        self.role
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireRoleToolTemplate {
    role: AgentRole,
    #[serde(deserialize_with = "de_tools")]
    tools: Vec<GitVaneTool>,
}

impl<'de> Deserialize<'de> for RoleToolTemplate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let wire = WireRoleToolTemplate::deserialize(deserializer)?;
        let expected = role_tools(wire.role);
        if wire.tools.len() != expected.len()
            || expected.iter().any(|tool| !wire.tools.contains(tool))
        {
            return Err(D::Error::custom("invalid role tool set"));
        }
        Ok(Self { role: wire.role, tools: wire.tools })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunToolGrant {
    run_id: AgentRunId,
    #[serde(deserialize_with = "de_fence")]
    fence: u64,
    #[serde(deserialize_with = "de_digest")]
    configuration_digest: String,
    #[serde(deserialize_with = "de_tools")]
    approved_tools: Vec<GitVaneTool>,
    #[serde(deserialize_with = "de_timestamp")]
    expires_at_ms: i64,
}

impl RunToolGrant {
    pub fn new(
        run_id: AgentRunId,
        fence: u64,
        configuration_digest: String,
        approved_tools: Vec<GitVaneTool>,
        expires_at_ms: i64,
    ) -> Result<Self> {
        if fence == 0
            || !valid_digest(&configuration_digest)
            || !valid_tool_list(&approved_tools)
            || expires_at_ms <= 0
        {
            return Err(invalid("run tool grant"));
        }
        if mixes_retrieval_with_document_edge(&approved_tools) {
            return Err(tooling_rejection(AgentToolingRejection::RetrievalWithDocumentEdge));
        }
        Ok(Self { run_id, fence, configuration_digest, approved_tools, expires_at_ms })
    }

    pub fn approved_tools(&self) -> &[GitVaneTool] {
        &self.approved_tools
    }

    pub fn run_id(&self) -> AgentRunId {
        self.run_id
    }

    pub fn fence(&self) -> u64 {
        self.fence
    }

    pub fn configuration_digest(&self) -> &str {
        &self.configuration_digest
    }

    pub fn expires_at_ms(&self) -> i64 {
        self.expires_at_ms
    }

    pub fn may_ask_for(&self, used_once: &[GitVaneTool], tool: GitVaneTool) -> bool {
        let together = [self.approved_tools.as_slice(), used_once, &[tool]].concat();
        !mixes_retrieval_with_document_edge(&together)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitingToolCall {
    pub call_id: String,
    pub run_id: AgentRunId,
    pub fence: u64,
    pub sequence: u64,
    pub tool: GitVaneTool,
    pub argument_sha256: String,
    pub arguments: String,
    pub hidden_characters: usize,
    pub asked_at_ms: i64,
    pub deadline_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolCallAnswer {
    pub call_id: String,
    pub argument_sha256: String,
    pub approve: bool,
    pub by: ToolCallAnswerer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolCallAnswerer {
    App,
    Cli,
    Phone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolDecisionSource {
    Broker,
    Role,
    RepositoryPolicy,
    UserApproval,
    RunFence,
    Validation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum ToolDecision {
    Allowed,
    Denied { source: ToolDecisionSource },
    Answered { by: ToolCallAnswerer, approved: bool },
    Attempted,
    AuthorizationFailed,
}

impl ToolDecision {
    pub const fn approved_once(self) -> bool {
        matches!(self, Self::Answered { approved: true, .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolCallRecord {
    run_id: AgentRunId,
    #[serde(deserialize_with = "de_fence")]
    fence: u64,
    #[serde(deserialize_with = "de_sequence")]
    sequence: u64,
    #[serde(deserialize_with = "de_identifier")]
    server: String,
    #[serde(deserialize_with = "de_identifier")]
    tool: String,
    decision: ToolDecision,
    #[serde(deserialize_with = "de_digest")]
    argument_sha256: String,
    #[serde(deserialize_with = "de_optional_digest")]
    result_sha256: Option<String>,
    #[serde(deserialize_with = "de_elapsed")]
    elapsed_ms: u64,
}

pub struct ToolCallRecordInput {
    pub run_id: AgentRunId,
    pub fence: u64,
    pub sequence: u64,
    pub server: String,
    pub tool: String,
    pub decision: ToolDecision,
    pub argument_sha256: String,
    pub result_sha256: Option<String>,
    pub elapsed_ms: u64,
}

impl ToolCallRecord {
    pub fn new(input: ToolCallRecordInput) -> Result<Self> {
        let ToolCallRecordInput {
            run_id,
            fence,
            sequence,
            server,
            tool,
            decision,
            argument_sha256,
            result_sha256,
            elapsed_ms,
        } = input;
        if fence == 0
            || sequence == 0
            || !valid_identifier(&server, MAX_TOOL_IDENTIFIER_BYTES)
            || !valid_identifier(&tool, MAX_TOOL_IDENTIFIER_BYTES)
            || !valid_digest(&argument_sha256)
            || result_sha256.as_deref().is_some_and(|value| !valid_digest(value))
            || elapsed_ms > MAX_TOOL_CALL_ELAPSED_MS
        {
            return Err(invalid("tool call record"));
        }
        Ok(Self {
            run_id,
            fence,
            sequence,
            server,
            tool,
            decision,
            argument_sha256,
            result_sha256,
            elapsed_ms,
        })
    }

    pub fn run_id(&self) -> AgentRunId {
        self.run_id
    }
    pub fn fence(&self) -> u64 {
        self.fence
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn server(&self) -> &str {
        &self.server
    }
    pub fn tool(&self) -> &str {
        &self.tool
    }
    pub fn decision(&self) -> ToolDecision {
        self.decision
    }
    pub fn argument_sha256(&self) -> &str {
        &self.argument_sha256
    }
    pub fn result_sha256(&self) -> Option<&str> {
        self.result_sha256.as_deref()
    }
    pub fn elapsed_ms(&self) -> u64 {
        self.elapsed_ms
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelLane {
    SubscriptionCli,
    ApiKey,
    LocalInference,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct CliSessionId(String);

impl CliSessionId {
    pub fn new(value: String) -> Result<Self> {
        Self::try_from(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CliSessionId {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if !valid_identifier(&value, MAX_CLI_SESSION_ID_BYTES) {
            return Err(invalid("CLI session id"));
        }
        Ok(Self(value))
    }
}

impl From<CliSessionId> for String {
    fn from(value: CliSessionId) -> Self {
        value.0
    }
}

impl<'de> Deserialize<'de> for CliSessionId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        de_checked_text(
            deserializer,
            |value| valid_identifier(value, MAX_CLI_SESSION_ID_BYTES),
            "invalid CLI session id",
        )
        .map(Self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LimitKind {
    Rate,
    SpendCap,
    Quota,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct PositiveTimestamp(i64);

impl PositiveTimestamp {
    pub fn new(value: i64) -> Result<Self> {
        Self::try_from(value)
    }

    pub fn value(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for PositiveTimestamp {
    type Error = Error;

    fn try_from(value: i64) -> Result<Self> {
        if value <= 0 {
            return Err(invalid("timestamp"));
        }
        Ok(Self(value))
    }
}

impl From<PositiveTimestamp> for i64 {
    fn from(value: PositiveTimestamp) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum ResetTime {
    Stated {
        #[serde(rename = "atMs")]
        at_ms: PositiveTimestamp,
    },
    Estimated {
        #[serde(rename = "atMs")]
        at_ms: PositiveTimestamp,
    },
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LimitSignal {
    kind: LimitKind,
    reset: ResetTime,
    #[serde(deserialize_with = "de_identifier")]
    source: String,
}

impl LimitSignal {
    pub fn new(kind: LimitKind, reset: ResetTime, source: String) -> Result<Self> {
        if !valid_identifier(&source, MAX_TOOL_IDENTIFIER_BYTES) {
            return Err(invalid("limit source"));
        }
        Ok(Self { kind, reset, source })
    }

    pub fn kind(&self) -> LimitKind {
        self.kind
    }
    pub fn reset(&self) -> ResetTime {
        self.reset
    }
    pub fn source(&self) -> &str {
        &self.source
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelProvenance {
    run_id: AgentRunId,
    #[serde(deserialize_with = "de_fence")]
    fence: u64,
    lane: ModelLane,
    account_id: AccountId,
    cli: AccountToolKind,
    #[serde(deserialize_with = "de_model_field")]
    cli_version: String,
    #[serde(deserialize_with = "de_model_field")]
    model_id: String,
    #[serde(deserialize_with = "de_model_field")]
    mcp_protocol_version: String,
}

impl ModelProvenance {
    pub fn run_id(&self) -> AgentRunId {
        self.run_id
    }
    pub fn fence(&self) -> u64 {
        self.fence
    }
    pub fn lane(&self) -> ModelLane {
        self.lane
    }
    pub fn account_id(&self) -> &AccountId {
        &self.account_id
    }
    pub fn cli(&self) -> AccountToolKind {
        self.cli
    }
    pub fn cli_version(&self) -> &str {
        &self.cli_version
    }
    pub fn model_id(&self) -> &str {
        &self.model_id
    }
    pub fn mcp_protocol_version(&self) -> &str {
        &self.mcp_protocol_version
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryStatusRequest {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitDiffRequest {
    pub path: ToolPath,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewSuggestionDraftRequest {
    pub path: ToolPath,
    pub expected_base_oid: ToolOid,
    pub body: ToolText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitProposalRequest {
    pub expected_base_oid: ToolOid,
    pub message: ToolText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictProposalRequest {
    pub path: ToolPath,
    pub expected_base_oid: ToolOid,
    pub resolution: ToolText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamDocumentEdgeEdit {
    Link,
    Unlink,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamDocumentEdgeRequest {
    pub document: ToolIdentifier,
    pub from: ToolIdentifier,
    pub to: ToolIdentifier,
    pub edit: TeamDocumentEdgeEdit,
}

macro_rules! retrieval_string {
    ($name:ident, $check:expr, $reject:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: String) -> Result<Self> {
                Self::try_from(value)
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = Error;

            fn try_from(value: String) -> Result<Self> {
                if !($check)(value.as_str()) {
                    return Err($reject);
                }
                Ok(Self(value))
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

fn tooling_rejection(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

retrieval_string!(BlobOid, valid_tool_oid, tooling_rejection(AgentToolingRejection::OidRejected));
retrieval_string!(
    RetrievalPath,
    valid_tool_path,
    tooling_rejection(AgentToolingRejection::PathRejected)
);
retrieval_string!(
    RetrievalRepository,
    |value: &str| valid_text(value, MAX_REPOSITORY_IDENTITY_BYTES),
    invalid("retrieval repository")
);
retrieval_string!(
    RetrievedText,
    |value: &str| value.len() <= MAX_RETRIEVAL_TEXT_BYTES,
    tooling_rejection(AgentToolingRejection::LimitExceeded)
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "WireLineRange")]
pub struct LineRange {
    start: u32,
    end: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireLineRange {
    start: u32,
    end: u32,
}

impl LineRange {
    pub fn new(start: u32, end: u32) -> Result<Self> {
        if end < start {
            return Err(tooling_rejection(AgentToolingRejection::RangeRejected));
        }
        Ok(Self { start, end })
    }

    pub const fn start(self) -> u32 {
        self.start
    }

    pub const fn end(self) -> u32 {
        self.end
    }
}

impl TryFrom<WireLineRange> for LineRange {
    type Error = Error;

    fn try_from(wire: WireLineRange) -> Result<Self> {
        Self::new(wire.start, wire.end)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum RetrievalSource {
    LocalObject,
    PeerAnnotation {
        #[serde(rename = "deviceId")]
        device_id: ToolIdentifier,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalTrust {
    Untrusted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetrievalExcerpt {
    pub repository: RetrievalRepository,
    pub blob_oid: BlobOid,
    pub path: RetrievalPath,
    pub line_range: LineRange,
    pub source: RetrievalSource,
    pub trust: RetrievalTrust,
    pub text: RetrievedText,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeTreeEntry {
    pub path: RetrievalPath,
    pub blob_oid: BlobOid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeGrepRequest {
    pub pattern: ToolText,
    pub path: Option<RetrievalPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeTreeRequest {
    pub path: Option<RetrievalPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BlobReadRequest {
    pub blob_oid: BlobOid,
    pub path: RetrievalPath,
    pub line_range: Option<LineRange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeSearchRequest {
    pub query: ToolText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", content = "arguments", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToolCallInput {
    RepositoryStatus(RepositoryStatusRequest),
    CommitDiff(CommitDiffRequest),
    ReviewSuggestionDraft(ReviewSuggestionDraftRequest),
    CommitProposal(CommitProposalRequest),
    ConflictProposal(ConflictProposalRequest),
    TeamDocumentEdge(TeamDocumentEdgeRequest),
    CodeGrep(CodeGrepRequest),
    CodeTree(CodeTreeRequest),
    BlobRead(BlobReadRequest),
    CodeSearch(CodeSearchRequest),
}

impl ToolCallInput {
    pub const fn tool(&self) -> GitVaneTool {
        match self {
            Self::RepositoryStatus(_) => GitVaneTool::RepositoryStatus,
            Self::CommitDiff(_) => GitVaneTool::CommitDiff,
            Self::ReviewSuggestionDraft(_) => GitVaneTool::ReviewSuggestionDraft,
            Self::CommitProposal(_) => GitVaneTool::CommitProposal,
            Self::ConflictProposal(_) => GitVaneTool::ConflictProposal,
            Self::TeamDocumentEdge(_) => GitVaneTool::TeamDocumentEdge,
            Self::CodeGrep(_) => GitVaneTool::CodeGrep,
            Self::CodeTree(_) => GitVaneTool::CodeTree,
            Self::BlobRead(_) => GitVaneTool::BlobRead,
            Self::CodeSearch(_) => GitVaneTool::CodeSearch,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "data",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ToolResult {
    RepositoryStatus {
        clean: bool,
    },
    CommitDiff {
        patch: ToolPatch,
    },
    ReviewSuggestionDraft {
        #[serde(rename = "draftId")]
        draft_id: AgentProposalDraftRef,
        preview: ReviewSuggestionDraftRequest,
    },
    CommitProposal {
        #[serde(rename = "proposalId")]
        proposal_id: AgentProposalDraftRef,
        preview: CommitProposalRequest,
    },
    ConflictProposal {
        #[serde(rename = "proposalId")]
        proposal_id: AgentProposalDraftRef,
        preview: ConflictProposalRequest,
    },
    TeamDocumentEdge {
        #[serde(rename = "proposalId")]
        proposal_id: AgentProposalDraftRef,
        preview: TeamDocumentEdgeRequest,
    },
    CodeGrep {
        excerpts: Vec<RetrievalExcerpt>,
        truncated: bool,
    },
    CodeTree {
        entries: Vec<CodeTreeEntry>,
        truncated: bool,
    },
    BlobRead {
        excerpt: RetrievalExcerpt,
    },
    CodeSearch {
        excerpts: Vec<RetrievalExcerpt>,
        truncated: bool,
        complete: bool,
    },
    Rejected {
        reason: ToolText,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolCallOutput {
    content: ToolResult,
    is_error: bool,
}

impl ToolCallOutput {
    pub fn new(content: ToolResult, is_error: bool) -> Result<Self> {
        let output = Self { content, is_error };
        let mut counter = PayloadCounter { written: 0 };
        serde_json::to_writer(&mut counter, &output).map_err(|_| invalid("tool call output"))?;
        Ok(output)
    }

    pub fn content(&self) -> &ToolResult {
        &self.content
    }

    pub fn is_error(&self) -> bool {
        self.is_error
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireToolCallOutput {
    content: ToolResult,
    is_error: bool,
}

struct PayloadCounter {
    written: usize,
}

impl Write for PayloadCounter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_TOOL_PAYLOAD_BYTES - self.written {
            return Err(io::Error::from(io::ErrorKind::FileTooLarge));
        }
        self.written += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'de> Deserialize<'de> for ToolCallOutput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let wire = WireToolCallOutput::deserialize(deserializer)?;
        Self::new(wire.content, wire.is_error).map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpServerActivation {
    #[serde(deserialize_with = "de_repository_identity")]
    repository_identity: String,
    #[serde(deserialize_with = "de_identifier")]
    server_id: String,
    #[serde(deserialize_with = "de_digest")]
    definition_digest: String,
    active: bool,
    #[serde(deserialize_with = "de_timestamp")]
    updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpServerDisplayDefinition {
    pub id: String,
    pub transport: McpServerTransport,
    pub executable: String,
    pub workdir: Option<String>,
}

impl From<&McpServerDefinition> for McpServerDisplayDefinition {
    fn from(definition: &McpServerDefinition) -> Self {
        Self {
            id: definition.id.clone(),
            transport: definition.transport,
            executable: definition.executable.clone(),
            workdir: definition.workdir.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpServerStatus {
    pub server_id: String,
    pub effective_digest: String,
    pub definition: Option<McpServerDisplayDefinition>,
    pub activation: Option<McpServerActivation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolingConfigurationStatus {
    pub servers: Vec<McpServerStatus>,
    pub approval_scope: ToolApprovalScope,
    pub approved_tools: Option<Vec<GitVaneTool>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedToolApproval {
    #[serde(default)]
    pub saved_at_seconds: Option<i64>,
    pub id: String,
    pub origin_repository_identity: String,
    pub repository_path: Option<String>,
    pub approval: ToolApproval,
}

impl McpServerActivation {
    pub fn new(
        repository_identity: String,
        server_id: String,
        definition_digest: String,
        active: bool,
        updated_at_ms: i64,
    ) -> Result<Self> {
        if !valid_text(&repository_identity, MAX_REPOSITORY_IDENTITY_BYTES) {
            return Err(invalid("repository identity"));
        }
        if !valid_identifier(&server_id, MAX_TOOL_IDENTIFIER_BYTES) {
            return Err(invalid("server id"));
        }
        if !valid_digest(&definition_digest) {
            return Err(invalid("definition digest"));
        }
        if updated_at_ms <= 0 {
            return Err(invalid("timestamp"));
        }
        Ok(Self { repository_identity, server_id, definition_digest, active, updated_at_ms })
    }

    pub fn repository_identity(&self) -> &str {
        &self.repository_identity
    }
    pub fn server_id(&self) -> &str {
        &self.server_id
    }
    pub fn definition_digest(&self) -> &str {
        &self.definition_digest
    }
    pub fn active(&self) -> bool {
        self.active
    }
    pub fn updated_at_ms(&self) -> i64 {
        self.updated_at_ms
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolGrantPreviewDecision {
    pub tool: GitVaneTool,
    pub decision: ToolDecision,
}

fn de_policy_decisions<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<ToolGrantPreviewDecision>, D::Error> {
    struct PolicyDecisionVisitor;

    impl<'de> serde::de::Visitor<'de> for PolicyDecisionVisitor {
        type Value = Vec<ToolGrantPreviewDecision>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a bounded set of policy decisions")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut sequence: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut decisions = Vec::new();
            while let Some(decision) = sequence.next_element::<ToolGrantPreviewDecision>()? {
                if decisions.len() == MAX_ROLE_TOOLS
                    || decisions
                        .iter()
                        .any(|seen: &ToolGrantPreviewDecision| seen.tool == decision.tool)
                {
                    return Err(A::Error::custom("invalid policy decision set"));
                }
                decisions.push(decision);
            }
            Ok(decisions)
        }
    }

    deserializer.deserialize_seq(PolicyDecisionVisitor)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunToolGrantPreview {
    run_id: AgentRunId,
    #[serde(deserialize_with = "de_fence")]
    fence: u64,
    role_template: RoleToolTemplate,
    #[serde(deserialize_with = "de_policy_decisions")]
    policy_decisions: Vec<ToolGrantPreviewDecision>,
    #[serde(deserialize_with = "de_identifier")]
    server: String,
    #[serde(deserialize_with = "de_digest")]
    configuration_digest: String,
}

impl RunToolGrantPreview {
    pub fn new(
        run_id: AgentRunId,
        fence: u64,
        role_template: RoleToolTemplate,
        policy_decisions: Vec<ToolGrantPreviewDecision>,
        server: String,
        configuration_digest: String,
    ) -> Result<Self> {
        if fence == 0
            || policy_decisions.len() > MAX_ROLE_TOOLS
            || policy_decisions.iter().enumerate().any(|(index, decision)| {
                policy_decisions[..index].iter().any(|seen| seen.tool == decision.tool)
            })
            || !valid_identifier(&server, MAX_TOOL_IDENTIFIER_BYTES)
            || !valid_digest(&configuration_digest)
        {
            return Err(invalid("run tool grant preview"));
        }
        Ok(Self { run_id, fence, role_template, policy_decisions, server, configuration_digest })
    }

    pub fn run_id(&self) -> AgentRunId {
        self.run_id
    }
    pub fn fence(&self) -> u64 {
        self.fence
    }
    pub fn role_template(&self) -> &RoleToolTemplate {
        &self.role_template
    }
    pub fn policy_decisions(&self) -> &[ToolGrantPreviewDecision] {
        &self.policy_decisions
    }
    pub fn server(&self) -> &str {
        &self.server
    }
    pub fn configuration_digest(&self) -> &str {
        &self.configuration_digest
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum AgentStreamEvent {
    Started {
        #[serde(rename = "modelId")]
        model_id: ModelField,
        #[serde(rename = "cliVersion")]
        cli_version: ModelField,
        #[serde(rename = "sessionId")]
        session_id: CliSessionId,
    },
    ToolUse {
        server: ToolIdentifier,
        tool: ToolIdentifier,
    },
    Limit(LimitSignal),
    Completed {
        success: bool,
    },
}
