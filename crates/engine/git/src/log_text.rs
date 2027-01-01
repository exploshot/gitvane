use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;

use encoding_rs::{Encoding, UTF_8};
use git2::{Commit, ErrorCode, Mailmap, Odb, Oid, Repository, Time};
use jiff::Timestamp;
use jiff::fmt::strtime;
use jiff::tz::{Offset, TimeZone};
use shared_errors::Error;
use shared_types::BranchRef;
use unicode_width::UnicodeWidthStr;

use crate::branches::list_branch_refs_bounded;
use crate::caller_config;
use crate::describe::{DescribeOutcome, DescribeSpec, TagRef, load_tags, name_commit};
use crate::git_environment::{GitEnvironmentPolicy, optional_config, readable_repo_config};
use crate::history_topology::ReplaceMap;
use crate::log_walk::{LOG_OPERATION, log_author, log_mailmap, mapped_signature};
use crate::repository::git_err;

const ABBREVIATION_KEY: &str = "core.abbrev";
const DATE_KEY: &str = "log.date";
const DEFAULT_ABBREVIATION: usize = 7;
const MIN_ABBREVIATION: usize = 4;
const UNKNOWN_ABBREVIATION: &str = "core.abbrev is not supported";
const UNKNOWN_DATE_STYLE: &str = "date style is not supported";
const UNKNOWN_PLACEHOLDER: &str = "unknown format placeholder %";
const FORMAT_TOO_LARGE: &str = "formatted log exceeds the remote response budget";
const FORMAT_NOT_TEXT: &str = "format produces bytes that are not UTF-8";
const MAX_FORMATTED_BYTES: usize = shared_types::remote_protocol::MAX_RESPONSE_BYTES / 8;
const OBJECTS_DIRECTORY: &str = "objects";
const PACK_DIRECTORY: &str = "pack";
const PACK_HEADER_BYTES: usize = 12;
const PACK_COUNT_BYTES: usize = 4;
const BODY_INDENT: &str = "    ";
const TAB_COLUMNS: usize = 8;
const BLANKS: [char; 4] = [' ', '\t', '\n', '\r'];
const FORMAT_OPENING: &[u8] = b"$Format:";
const FORMAT_CLOSING: u8 = b'$';
const PLACEHOLDER_SIGN: u8 = b'%';
const HEXADECIMAL: u32 = 16;
const DESCRIBE_OPENING: &[u8] = b"(describe";
const DESCRIBE_CLOSING: u8 = b')';
const DESCRIBE_LIMIT: usize = 8;
const DESCRIBE_PATTERN_LIMIT: usize = 16;
const PERSON_DATES: [(u8, &str); 7] = [
    (b'd', "default"),
    (b'D', "rfc"),
    (b'r', "relative"),
    (b't', "unix"),
    (b'i', "iso"),
    (b'I', "iso-strict"),
    (b's', "short"),
];
const DEFAULT_NOTES_REF: &str = "refs/notes/commits";
const LOCAL_SUFFIX: &str = "-local";
const DEFAULT_LAYOUT: &str = "%a %b %-d %H:%M:%S %Y %z";
const LOCAL_LAYOUT: &str = "%a %b %-d %H:%M:%S %Y";
const STRICT_LAYOUT: &str = "%Y-%m-%dT%H:%M:%S%:z";
const STRICT_UTC_LAYOUT: &str = "%Y-%m-%dT%H:%M:%SZ";
const SECONDS_PER_MINUTE: i32 = 60;
const MAX_OFFSET_MINUTES: i32 = 25 * SECONDS_PER_MINUTE + 59;
const CLOCK_AGES: [(i64, i64, &str); 3] =
    [(90, 60, "second"), (90, 60, "minute"), (36, 24, "hour")];
const CALENDAR_AGES: [(i64, i64, &str); 3] = [(14, 1, "day"), (70, 7, "week"), (365, 30, "month")];
const MONTHS_PER_YEAR: i64 = 12;
const DAYS_PER_YEAR: i64 = 365;
const HALF_YEAR_DAYS: i64 = 183;
const MAX_AGE_WITH_MONTHS_DAYS: i64 = 5 * DAYS_PER_YEAR;

pub(crate) struct LogText<'a> {
    repo: &'a Repository,
    odb: Odb<'a>,
    oneline: bool,
    abbreviation: usize,
    mailmap: Option<Mailmap>,
    notes_ref: Option<String>,
    date: DateStyle,
    replace: ReplaceMap,
}

impl<'a> LogText<'a> {
    pub(crate) fn new(repo: &'a Repository, oneline: bool) -> Result<Self, Error> {
        let config = readable_repo_config(repo, LOG_OPERATION)?;
        let notes_ref = repo.note_default_ref().map_err(log_error)?;
        let noted =
            !oneline && optional_config(repo.find_reference(&notes_ref), LOG_OPERATION)?.is_some();
        let date =
            optional_config(config.get_string(DATE_KEY), LOG_OPERATION)?.filter(|_| !oneline);
        Ok(Self {
            repo,
            odb: repo.odb().map_err(log_error)?,
            oneline,
            abbreviation: abbreviation_length(repo, &config)?,
            mailmap: log_mailmap(repo)?,
            notes_ref: noted.then_some(notes_ref),
            date: date.as_deref().map_or(Ok(DateStyle::default()), DateStyle::named)?,
            replace: ReplaceMap::load(repo)?,
        })
    }

    pub(crate) fn render(&self, oid: Oid, parents: Option<&[Oid]>) -> Result<String, Error> {
        let commit = self.repo.find_commit(self.replace.resolve(oid)).map_err(log_error)?;
        let encoding = commit.message_encoding().map_err(log_error)?;
        let message = decode_bytes(commit.message_raw_bytes(), encoding);
        if self.oneline {
            let (subject, _) = subject_and_body(&message);
            return Ok(format!("{} {subject}\n", self.abbreviated(oid)?));
        }
        let lines = message
            .split('\n')
            .map(|line| line.trim_end_matches(BLANKS))
            .skip_while(|line| line.is_empty());
        let mut text = format!("commit {oid}\n");
        self.push_merge(&mut text, &commit, parents)?;
        let author = log_author(&commit, self.mailmap.as_ref())?;
        let raw_author = commit.author();
        let mailmap_applied = self.mailmap.is_some()
            && !raw_author.name_bytes().is_empty()
            && !raw_author.email_bytes().is_empty();
        let author_encoding = if mailmap_applied { None } else { encoding };
        text.push_str("Author: ");
        text.push_str(&decode_bytes(author.name_bytes(), author_encoding));
        text.push_str(" <");
        text.push_str(&decode_bytes(author.email_bytes(), author_encoding));
        text.push_str(">\nDate:   ");
        text.push_str(&self.date.render(author.when())?);
        text.push_str("\n\n");
        for line in lines {
            text.push_str(BODY_INDENT);
            push_expanded(&mut text, line);
            text.push('\n');
        }
        text.truncate(text.trim_end_matches(BLANKS).len());
        text.push('\n');
        self.push_notes(&mut text, oid)?;
        Ok(text)
    }

    fn push_merge(
        &self,
        text: &mut String,
        commit: &Commit<'_>,
        parents: Option<&[Oid]>,
    ) -> Result<(), Error> {
        let parents =
            parents.map_or_else(|| commit.parent_ids().collect::<Vec<_>>(), <[Oid]>::to_vec);
        if parents.len() > 1 {
            text.push_str("Merge:");
            for parent in parents {
                text.push(' ');
                text.push_str(&self.abbreviated(parent)?);
            }
            text.push('\n');
        }
        Ok(())
    }

    fn push_notes(&self, text: &mut String, oid: Oid) -> Result<(), Error> {
        let Some(notes_ref) = self.notes_ref.as_deref() else { return Ok(()) };
        let note = optional_config(self.repo.find_note(Some(notes_ref), oid), LOG_OPERATION)?;
        let Some(note) = note else { return Ok(()) };
        let message = decode_bytes(note.message_bytes(), None);
        if notes_ref == DEFAULT_NOTES_REF {
            text.push_str("\nNotes:\n");
        } else {
            let name = notes_ref.trim_start_matches("refs/").trim_start_matches("notes/");
            text.push_str("\nNotes (");
            text.push_str(name);
            text.push_str("):\n");
        }
        for line in message.split_terminator('\n') {
            text.push_str(BODY_INDENT);
            text.push_str(line);
            text.push('\n');
        }
        Ok(())
    }

    fn abbreviated(&self, oid: Oid) -> Result<String, Error> {
        unique_abbreviation(&self.odb, oid, self.abbreviation)
    }
}

pub(crate) fn unique_abbreviation(odb: &Odb<'_>, oid: Oid, least: usize) -> Result<String, Error> {
    let mut name = oid.to_string();
    for length in least..name.len() {
        let prefix = Oid::from_str_ext(&name[..length], oid.object_format());
        match prefix.and_then(|prefix| odb.exists_prefix(prefix, length)) {
            Err(error) if error.code() == ErrorCode::Ambiguous => {}
            Err(error) if error.code() != ErrorCode::NotFound => return Err(log_error(error)),
            Ok(_) | Err(_) => {
                name.truncate(length);
                break;
            }
        }
    }
    Ok(name)
}

fn subject_and_body(message: &str) -> (String, &str) {
    let blank = |line: &&str| line.trim_end_matches(BLANKS).is_empty();
    let mut lines = message.split_inclusive('\n').peekable();
    let mut read = 0;
    while let Some(line) = lines.next_if(blank) {
        read += line.len();
    }
    let mut subject = Vec::new();
    while let Some(line) = lines.next_if(|line| !blank(line)) {
        read += line.len();
        subject.push(line.trim_end_matches(BLANKS));
    }
    while let Some(line) = lines.next_if(blank) {
        read += line.len();
    }
    (subject.join(" "), &message[read..])
}

pub fn format_commits(
    repo_path: &str,
    commits: &[String],
    template: &str,
    date: Option<&str>,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    checkpoint()?;
    let Some(first) = commits.first() else { return Ok(Vec::new()) };
    let repo = caller_config::open(repo_path, environment)?;
    let mut log = LogText::new(&repo, false)?;
    if let Some(style) = date {
        log.date = DateStyle::named(style)?;
    }
    let first = crate::validation::validated_oid(first)?;
    let mut reader = ExportSubstitution::new(log, repo_path, first, checkpoint)?;
    let mut total = 0;
    let mut formatted = Vec::with_capacity(commits.len());
    for commit in commits {
        checkpoint()?;
        reader.select(crate::validation::validated_oid(commit)?)?;
        let mut expanded = Substituted::default();
        let limit = MAX_FORMATTED_BYTES - total;
        if !reader.expand(&mut expanded, template.as_bytes(), limit)? {
            return Err(Error::Validation { reason: FORMAT_TOO_LARGE.to_owned() });
        }
        if let Some(name) = expanded.unknown {
            return Err(Error::Validation { reason: format!("{UNKNOWN_PLACEHOLDER}{name}") });
        }
        total += expanded.content.len();
        formatted.push(
            String::from_utf8(expanded.content)
                .map_err(|_| Error::Validation { reason: FORMAT_NOT_TEXT.to_owned() })?,
        );
    }
    Ok(formatted)
}

#[derive(Default)]
pub(crate) struct Substituted {
    pub(crate) content: Vec<u8>,
    pub(crate) unknown: Option<String>,
}

struct Selected<'a> {
    oid: Oid,
    commit: Commit<'a>,
    message: String,
    subject: String,
    body: String,
    decorations: OnceCell<String>,
    descriptions: RefCell<HashMap<Vec<u8>, String>>,
}

impl<'a> Selected<'a> {
    fn load(log: &LogText<'a>, oid: Oid) -> Result<Self, Error> {
        let commit = log.repo.find_commit(log.replace.resolve(oid)).map_err(log_error)?;
        let encoding = commit.message_encoding().map_err(log_error)?;
        let message = decode_bytes(commit.message_raw_bytes(), encoding).into_owned();
        let (subject, body) = subject_and_body(&message);
        let body = body.to_owned();
        Ok(Self {
            oid,
            commit,
            message,
            subject,
            body,
            decorations: OnceCell::new(),
            descriptions: RefCell::new(HashMap::new()),
        })
    }
}

pub(crate) struct ExportSubstitution<'a> {
    log: LogText<'a>,
    repo_path: &'a str,
    selected: Selected<'a>,
    mailmap: Mailmap,
    branches: OnceCell<Vec<BranchRef>>,
    tags: OnceCell<Vec<TagRef>>,
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
}

impl<'a> ExportSubstitution<'a> {
    pub(crate) fn new(
        log: LogText<'a>,
        repo_path: &'a str,
        oid: Oid,
        checkpoint: &'a dyn Fn() -> Result<(), Error>,
    ) -> Result<Self, Error> {
        Ok(Self {
            selected: Selected::load(&log, oid)?,
            mailmap: log.repo.mailmap().map_err(log_error)?,
            log,
            repo_path,
            branches: OnceCell::new(),
            tags: OnceCell::new(),
            checkpoint,
        })
    }

    fn select(&mut self, oid: Oid) -> Result<(), Error> {
        self.selected = Selected::load(&self.log, oid)?;
        Ok(())
    }

    pub(crate) fn substitute(
        &self,
        content: &[u8],
        limit: usize,
    ) -> Result<Option<Substituted>, Error> {
        (self.checkpoint)()?;
        let mut expanded = Substituted::default();
        let mut rest = content;
        while let Some(start) =
            rest.windows(FORMAT_OPENING.len()).position(|window| window == FORMAT_OPENING)
        {
            let (before, opened) = rest.split_at(start);
            let template = &opened[FORMAT_OPENING.len()..];
            let Some(end) = template.iter().position(|byte| *byte == FORMAT_CLOSING) else {
                break;
            };
            expanded.content.extend_from_slice(before);
            if !self.expand(&mut expanded, &template[..end], limit)? {
                return Ok(None);
            }
            rest = &template[end + 1..];
        }
        expanded.content.extend_from_slice(rest);
        Ok((expanded.content.len() <= limit).then_some(expanded))
    }

    fn expand(
        &self,
        expanded: &mut Substituted,
        template: &[u8],
        limit: usize,
    ) -> Result<bool, Error> {
        let mut rest = template;
        while let Some(at) = rest.iter().position(|byte| *byte == PLACEHOLDER_SIGN) {
            expanded.content.extend_from_slice(&rest[..at]);
            rest = &rest[at + 1..];
            let taken = match self.placeholder(rest)? {
                Some((value, taken)) => {
                    expanded.content.extend(value);
                    taken
                }
                None => {
                    expanded.content.push(PLACEHOLDER_SIGN);
                    expanded.unknown.get_or_insert_with(|| placeholder_name(rest));
                    0
                }
            };
            if expanded.content.len() > limit {
                return Ok(false);
            }
            rest = &rest[taken..];
        }
        expanded.content.extend_from_slice(rest);
        Ok(expanded.content.len() <= limit)
    }

    fn placeholder(&self, rest: &[u8]) -> Result<Option<(Vec<u8>, usize)>, Error> {
        Ok(match rest {
            [] | [PLACEHOLDER_SIGN, ..] => Some((vec![PLACEHOLDER_SIGN], rest.len().min(1))),
            [b'n', ..] => Some((vec![b'\n'], 1)),
            [b'x', high, low, ..] if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() => {
                let digits = String::from_utf8_lossy(&rest[1..3]);
                let byte = u8::from_str_radix(&digits, HEXADECIMAL).map_err(log_failure)?;
                Some((vec![byte], 3))
            }
            [b'(', ..] => self.described(rest)?,
            [who @ (b'a' | b'c'), field, ..] => {
                self.person(*who, *field)?.map(|value| (value.into_bytes(), 2))
            }
            [field, ..] => self.commit_field(*field)?.map(|value| (value.into_bytes(), 1)),
        })
    }

    fn commit_field(&self, field: u8) -> Result<Option<String>, Error> {
        let Selected { oid, commit, message, subject, body, .. } = &self.selected;
        Ok(Some(match field {
            b'H' => oid.to_string(),
            b'h' => self.log.abbreviated(*oid)?,
            b'T' => commit.tree_id().to_string(),
            b't' => self.log.abbreviated(commit.tree_id())?,
            b'P' => commit.parent_ids().map(|id| id.to_string()).collect::<Vec<_>>().join(" "),
            b'p' => commit
                .parent_ids()
                .map(|parent| self.log.abbreviated(parent))
                .collect::<Result<Vec<_>, _>>()?
                .join(" "),
            b's' => subject.clone(),
            b'f' => file_name_subject(message),
            b'b' => body.clone(),
            b'B' => message.clone(),
            b'D' => self.decorations()?.to_owned(),
            b'd' => match self.decorations()? {
                "" => String::new(),
                names => format!(" ({names})"),
            },
            _ => return Ok(None),
        }))
    }

    fn person(&self, who: u8, field: u8) -> Result<Option<String>, Error> {
        let commit = &self.selected.commit;
        let raw = if who == b'a' { commit.author() } else { commit.committer() };
        let encoding = commit.message_encoding().map_err(log_error)?;
        let mapped = matches!(field, b'N' | b'E')
            && !raw.name_bytes().is_empty()
            && !raw.email_bytes().is_empty();
        let (signature, encoding) = if mapped {
            (mapped_signature(&raw, encoding, Some(&self.mailmap))?, None)
        } else {
            (raw.to_owned(), encoding)
        };
        Ok(match field {
            b'n' | b'N' => Some(decode_bytes(signature.name_bytes(), encoding).into_owned()),
            b'e' | b'E' => Some(decode_bytes(signature.email_bytes(), encoding).into_owned()),
            _ => match PERSON_DATES.iter().find(|(letter, _)| *letter == field) {
                Some((_, "default")) => Some(self.log.date.render(signature.when())?),
                Some((_, style)) => Some(DateStyle::named(style)?.render(signature.when())?),
                None => None,
            },
        })
    }

    fn decorations(&self) -> Result<&str, Error> {
        let Selected { oid, decorations, .. } = &self.selected;
        if let Some(names) = decorations.get() {
            return Ok(names);
        }
        let repo = self.log.repo;
        let sha = oid.to_string();
        let mut names = Vec::new();
        let detached = match crate::own_head::held(repo)? {
            Some((own, branch)) => own.filter(|_| branch.is_none()),
            None if repo.head_detached().map_err(log_error)? => {
                repo.head().map_err(log_error)?.target()
            }
            None => None,
        };
        if detached == Some(*oid) {
            names.push("HEAD".to_owned());
        }
        let branches = match self.branches.get() {
            Some(branches) => branches,
            None => {
                let listed = list_branch_refs_bounded(self.repo_path, usize::MAX)?;
                self.branches.get_or_init(|| listed)
            }
        };
        let (current, mut others): (Vec<&BranchRef>, Vec<&BranchRef>) = branches
            .iter()
            .filter(|branch| branch.target_sha == sha)
            .partition(|branch| branch.is_head);
        names.extend(current.into_iter().map(BranchRef::decoration));
        let mut tags = self
            .tags()?
            .iter()
            .filter(|tag| tag.commit == *oid)
            .map(|tag| &tag.short)
            .collect::<Vec<_>>();
        tags.sort_by_key(|&name| std::cmp::Reverse(name));
        names.extend(tags.iter().map(|tag| format!("tag: {}", String::from_utf8_lossy(tag))));
        others.sort_by(|left, right| right.full_name.cmp(&left.full_name));
        names.extend(others.into_iter().map(BranchRef::decoration));
        Ok(decorations.get_or_init(|| names.join(", ")))
    }

    fn described(&self, rest: &[u8]) -> Result<Option<(Vec<u8>, usize)>, Error> {
        let Some(after) = rest.strip_prefix(DESCRIBE_OPENING) else { return Ok(None) };
        let Some(end) = after.iter().position(|byte| *byte == DESCRIBE_CLOSING) else {
            return Ok(None);
        };
        let options = &after[..end];
        let taken = DESCRIBE_OPENING.len() + end + 1;
        let descriptions = &self.selected.descriptions;
        if let Some(described) = descriptions.borrow().get(options) {
            return Ok(Some((described.clone().into_bytes(), taken)));
        }
        if descriptions.borrow().len() == DESCRIBE_LIMIT {
            return Ok(None);
        }
        let Some(request) = DescribeRequest::parse(options) else { return Ok(None) };
        let described = self.describe(&request)?;
        descriptions.borrow_mut().insert(options.to_vec(), described.clone());
        Ok(Some((described.into_bytes(), taken)))
    }

    fn describe(&self, request: &DescribeRequest<'_>) -> Result<String, Error> {
        let spec = DescribeSpec {
            tags: request.tags,
            abbrev: request.abbreviation,
            matching: request.matching.iter().map(|&glob| glob.to_owned()).collect(),
            excluding: request.excluding.iter().map(|&glob| glob.to_owned()).collect(),
            ..DescribeSpec::default()
        };
        let repo = self.log.repo;
        let abbreviation = self.log.abbreviation;
        let tags = self.tags()?;
        let outcome =
            name_commit(repo, tags, self.selected.oid, &spec, abbreviation, self.checkpoint)?;
        Ok(match outcome {
            DescribeOutcome::Described(name) => name,
            DescribeOutcome::Refused(_) => String::new(),
        })
    }

    fn tags(&self) -> Result<&[TagRef], Error> {
        if let Some(tags) = self.tags.get() {
            return Ok(tags);
        }
        let tags = load_tags(self.log.repo, false, self.checkpoint)?;
        Ok(self.tags.get_or_init(|| tags))
    }
}

fn placeholder_name(rest: &[u8]) -> String {
    let length = match rest {
        [b'(', ..] | [_, b'(', ..] => {
            match rest.iter().position(|byte| *byte == DESCRIBE_CLOSING) {
                Some(end) => end + 1,
                None => rest.len(),
            }
        }
        [b'a' | b'c' | b'g' | b'G' | b'-' | b'+' | b' ', _, ..] => 2,
        _ => 1,
    };
    String::from_utf8_lossy(&rest[..length.min(rest.len())]).into_owned()
}

fn file_name_subject(message: &str) -> String {
    let first = message.lines().find(|line| !line.trim_end_matches(BLANKS).is_empty());
    let mut name = String::new();
    let mut parted = false;
    for character in first.into_iter().flat_map(str::chars) {
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '.') {
            if parted && !name.is_empty() {
                name.push('-');
            }
            parted = false;
            if !(character == '.' && name.ends_with('.')) {
                name.push(character);
            }
        } else {
            parted = true;
        }
    }
    name.truncate(name.trim_end_matches(['.', '-']).len());
    name
}

#[derive(Default)]
struct DescribeRequest<'a> {
    tags: bool,
    abbreviation: Option<u32>,
    matching: Vec<&'a str>,
    excluding: Vec<&'a str>,
}

impl<'a> DescribeRequest<'a> {
    fn parse(options: &'a [u8]) -> Option<Self> {
        let mut request = Self::default();
        if options.is_empty() {
            return Some(request);
        }
        for option in std::str::from_utf8(options).ok()?.strip_prefix(':')?.split(',') {
            match option.split_once('=') {
                None if option == "tags" => request.tags = true,
                Some(("tags", value)) => request.tags = value.parse().ok()?,
                Some(("abbrev", value)) => request.abbreviation = Some(value.parse().ok()?),
                Some(("match", value)) => request.matching.push(value),
                Some(("exclude", value)) => request.excluding.push(value),
                _ => return None,
            }
        }
        let patterns = request.matching.len() + request.excluding.len();
        (patterns <= DESCRIBE_PATTERN_LIMIT).then_some(request)
    }
}

fn log_error(error: git2::Error) -> Error {
    git_err(LOG_OPERATION, error)
}

fn log_failure(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: LOG_OPERATION, detail: error.to_string() }
}

pub(crate) fn decode_bytes<'a>(
    bytes: &'a [u8],
    encoding: Option<&str>,
) -> std::borrow::Cow<'a, str> {
    match encoding {
        Some(label) if is_latin1_label(label) => decode_latin1(bytes),
        Some(label) => match Encoding::for_label(label.as_bytes()) {
            Some(encoding) => encoding.decode_without_bom_handling(bytes).0,
            None => UTF_8.decode_without_bom_handling(bytes).0,
        },
        None => UTF_8.decode_without_bom_handling(bytes).0,
    }
}

fn is_latin1_label(label: &str) -> bool {
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "iso-8859-1"
            | "iso8859-1"
            | "iso_8859-1"
            | "iso_8859-1:1987"
            | "iso-ir-100"
            | "latin1"
            | "latin-1"
            | "l1"
            | "ibm819"
            | "cp819"
            | "csisolatin1"
    )
}

fn decode_latin1(bytes: &[u8]) -> std::borrow::Cow<'static, str> {
    std::borrow::Cow::Owned(bytes.iter().map(|&byte| byte as char).collect())
}

fn push_expanded(text: &mut String, line: &str) {
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('\t') {
        if before.contains(char::is_control) {
            break;
        }
        text.push_str(before);
        let filled = TAB_COLUMNS - before.width() % TAB_COLUMNS;
        text.extend(std::iter::repeat_n(' ', filled));
        rest = after;
    }
    text.push_str(rest);
}

pub(crate) fn abbreviation_length(
    repo: &Repository,
    config: &git2::Config,
) -> Result<usize, Error> {
    let full = crate::validation::repository_oid_hex_len(repo).map_err(log_error)?;
    let configured = optional_config(config.get_string(ABBREVIATION_KEY), LOG_OPERATION)?
        .map(|value| value.to_ascii_lowercase());
    match configured.as_deref() {
        None | Some("auto") => {
            let bits = u64::BITS - packed_objects(repo)?.leading_zeros();
            Ok((bits.div_ceil(2) as usize).max(DEFAULT_ABBREVIATION))
        }
        Some("no" | "false" | "off") => Ok(full),
        Some(value) => {
            let length = value.parse::<usize>().map_err(log_failure)?;
            if length < MIN_ABBREVIATION {
                return Err(Error::Validation { reason: UNKNOWN_ABBREVIATION.to_owned() });
            }
            Ok(length.min(full))
        }
    }
}

fn packed_objects(repo: &Repository) -> Result<u64, Error> {
    let directory = repo.commondir().join(OBJECTS_DIRECTORY).join(PACK_DIRECTORY);
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if crate::validation::is_absent(&error) => return Ok(0),
        Err(error) => return Err(log_failure(error)),
    };
    let mut objects = 0;
    for entry in entries {
        let path = entry.map_err(log_failure)?.path();
        if path.extension().is_some_and(|extension| extension == PACK_DIRECTORY) {
            let mut header = [0; PACK_HEADER_BYTES];
            File::open(path)
                .and_then(|mut pack| pack.read_exact(&mut header))
                .map_err(log_failure)?;
            objects += header[PACK_HEADER_BYTES - PACK_COUNT_BYTES..]
                .iter()
                .fold(0, |count, byte| (count << u8::BITS) | u64::from(*byte));
        }
    }
    Ok(objects)
}

enum DateStyle {
    Relative,
    Layout { layout: String, local: bool },
}

impl Default for DateStyle {
    fn default() -> Self {
        Self::Layout { layout: DEFAULT_LAYOUT.to_owned(), local: false }
    }
}

impl DateStyle {
    fn named(value: &str) -> Result<Self, Error> {
        if let Some(layout) = value.strip_prefix("format:") {
            return Ok(Self::Layout { layout: layout.to_owned(), local: false });
        }
        if let Some(layout) = value.strip_prefix("format-local:") {
            return Ok(Self::Layout { layout: layout.to_owned(), local: true });
        }
        let local = value == "local" || value.ends_with(LOCAL_SUFFIX);
        let layout = match value.trim_end_matches(LOCAL_SUFFIX) {
            "relative" => return Ok(Self::Relative),
            "default" | "local" | "human" if local => LOCAL_LAYOUT,
            "default" | "human" => DEFAULT_LAYOUT,
            "iso" | "iso8601" => "%Y-%m-%d %H:%M:%S %z",
            "iso-strict" | "iso8601-strict" => STRICT_LAYOUT,
            "rfc" | "rfc2822" => "%a, %-d %b %Y %H:%M:%S %z",
            "short" => "%Y-%m-%d",
            "raw" => "%s %z",
            "unix" => "%s",
            automatic if automatic.starts_with("auto:") => DEFAULT_LAYOUT,
            _ => return Err(Error::Validation { reason: UNKNOWN_DATE_STYLE.to_owned() }),
        };
        Ok(Self::Layout { layout: layout.to_owned(), local })
    }

    fn render(&self, time: Time) -> Result<String, Error> {
        let Self::Layout { layout, local } = self else {
            return Ok(relative_date(Timestamp::now().as_second() - time.seconds()));
        };
        let minutes = time.offset_minutes();
        let zone = if *local {
            TimeZone::system()
        } else if minutes == 0 || minutes.abs() > MAX_OFFSET_MINUTES {
            TimeZone::UTC
        } else {
            let offset = Offset::from_seconds(minutes * SECONDS_PER_MINUTE).map_err(log_failure)?;
            TimeZone::fixed(offset)
        };
        let moment = Timestamp::from_second(time.seconds()).map_err(log_failure)?.to_zoned(zone);
        let strict_utc = layout == STRICT_LAYOUT && moment.offset() == Offset::UTC;
        let layout: &str = if strict_utc { STRICT_UTC_LAYOUT } else { layout };
        strtime::format(layout, &moment).map_err(log_failure)
    }
}

fn relative_date(mut age: i64) -> String {
    if age < 0 {
        return "in the future".to_owned();
    }
    for (limit, next, unit) in CLOCK_AGES {
        if age < limit {
            return ago(age, unit);
        }
        age = (age + next / 2) / next;
    }
    for (limit, size, unit) in CALENDAR_AGES {
        if age < limit {
            return ago((age + size / 2) / size, unit);
        }
    }
    if age >= MAX_AGE_WITH_MONTHS_DAYS {
        return ago((age + HALF_YEAR_DAYS) / DAYS_PER_YEAR, "year");
    }
    let months = (age * MONTHS_PER_YEAR * 2 + DAYS_PER_YEAR) / (DAYS_PER_YEAR * 2);
    let (years, months) = (months / MONTHS_PER_YEAR, months % MONTHS_PER_YEAR);
    if months == 0 {
        ago(years, "year")
    } else {
        format!("{}, {}", counted(years, "year"), ago(months, "month"))
    }
}

fn ago(count: i64, unit: &str) -> String {
    format!("{} ago", counted(count, unit))
}

fn counted(count: i64, unit: &str) -> String {
    if count == 1 { format!("1 {unit}") } else { format!("{count} {unit}s") }
}
