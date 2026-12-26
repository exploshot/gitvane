use std::path::Path;

use shared_errors::Error;
use shared_types::{SubmoduleIssue, SubmoduleIssueReason, SubmoduleUrl, SubmoduleUrlScheme};

use crate::remote_guard::{
    is_scp_like_remote_url, scp_hides_password, url_with_plain_ssh_login, url_without_userinfo,
};
use crate::submodules::limits::{
    MAX_GITMODULES_BYTES, MAX_GITMODULES_LINES, MAX_GITMODULES_STANZAS, MAX_SUBMODULE_NAME_BYTES,
    MAX_URL_BYTES,
};
use crate::submodules::safe_read::{BoundedRead, Located, OpenMode, Resolver, read_bounded};

const GITMODULES_FILE: &str = ".gitmodules";
const SUBMODULE_SECTION: &str = "submodule";
const PATH_KEY: &str = "path";
const URL_KEY: &str = "url";
const SCHEME_SEPARATOR: &str = "://";
const QUERY_SEPARATOR: char = '?';
const FRAGMENT_SEPARATOR: char = '#';
const CURRENT_DIR_PREFIX: &str = "./";
const PARENT_DIR_PREFIX: &str = "../";

#[derive(Default)]
pub(super) struct GitmodulesRead {
    pub stanzas: Vec<RawStanza>,
    pub truncated: bool,
}

pub(super) struct RawStanza {
    pub name: String,
    pub path: Option<String>,
    pub url: Option<String>,
}

pub(super) fn read_gitmodules(
    workdir: &Path,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    issues: &mut Vec<SubmoduleIssue>,
) -> Result<Option<GitmodulesRead>, Error> {
    let mut resolver = Resolver::new(workdir);
    let file = match resolver.locate(GITMODULES_FILE, OpenMode::Read) {
        Located::Opened(file) => file,
        Located::Absent => return Ok(None),
        Located::Symlink | Located::Refused => {
            return Ok(report(issues, SubmoduleIssueReason::GitmodulesIsSymlink));
        }
        Located::Unreadable => {
            return Ok(report(issues, SubmoduleIssueReason::GitmodulesUnreadable));
        }
    };
    match file.metadata() {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) | Err(_) => return Ok(report(issues, SubmoduleIssueReason::GitmodulesUnreadable)),
    }

    let bytes = match read_bounded(&file, MAX_GITMODULES_BYTES, checkpoint)? {
        BoundedRead::Complete(bytes) => bytes,
        BoundedRead::TooLarge => {
            return Ok(report(issues, SubmoduleIssueReason::GitmodulesTooLarge));
        }
        BoundedRead::Unreadable => {
            return Ok(report(issues, SubmoduleIssueReason::GitmodulesUnreadable));
        }
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(report(issues, SubmoduleIssueReason::GitmodulesMalformed));
    };

    match parse_gitmodules(&text) {
        Ok(read) => Ok(Some(read)),
        Err(()) => Ok(report(issues, SubmoduleIssueReason::GitmodulesMalformed)),
    }
}

fn report(
    issues: &mut Vec<SubmoduleIssue>,
    reason: SubmoduleIssueReason,
) -> Option<GitmodulesRead> {
    issues.push(SubmoduleIssue { path: None, reason });
    None
}

fn parse_gitmodules(text: &str) -> Result<GitmodulesRead, ()> {
    let mut read = GitmodulesRead::default();
    let mut current: Option<usize> = None;

    for (line_index, raw_line) in text.lines().enumerate() {
        if line_index >= MAX_GITMODULES_LINES {
            read.truncated = true;
            break;
        }
        if raw_line.chars().any(|value| value.is_control() && value != '\t') {
            return Err(());
        }
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.ends_with('\\') {
            return Err(());
        }

        if let Some(rest) = line.strip_prefix('[') {
            let (header, tail) = rest.split_once(']').ok_or(())?;
            current = match section_name(header)? {
                Some(name) => {
                    if read.stanzas.len() >= MAX_GITMODULES_STANZAS {
                        read.truncated = true;
                        break;
                    }
                    read.stanzas.push(RawStanza { name, path: None, url: None });
                    Some(read.stanzas.len() - 1)
                }
                None => None,
            };
            let tail = tail.trim();
            if !tail.is_empty() {
                assign_key(&mut read, current, tail)?;
            }
            continue;
        }

        assign_key(&mut read, current, line)?;
    }

    Ok(read)
}

fn section_name(header: &str) -> Result<Option<String>, ()> {
    let header = header.trim();
    let Some(prefix) = header.get(..SUBMODULE_SECTION.len()) else {
        return Ok(None);
    };
    if !prefix.eq_ignore_ascii_case(SUBMODULE_SECTION) {
        return Ok(None);
    }
    let rest = header.get(SUBMODULE_SECTION.len()..).ok_or(())?;
    // Legacy dotted `[submodule.name]` form, no space before '.'.
    if let Some(dotted) = rest.strip_prefix('.') {
        if dotted.is_empty() || dotted.len() > MAX_SUBMODULE_NAME_BYTES {
            return Err(());
        }
        return Ok(Some(dotted.to_string()));
    }
    let rest = rest.trim_start();
    if rest.is_empty() {
        return Err(());
    }
    let inner = rest.strip_prefix('"').ok_or(())?.strip_suffix('"').ok_or(())?;
    let mut name = String::new();
    let mut characters = inner.chars();
    while let Some(value) = characters.next() {
        match value {
            '\\' => name.push(match characters.next().ok_or(())? {
                '"' => '"',
                '\\' => '\\',
                _ => return Err(()),
            }),
            '"' => return Err(()),
            _ => name.push(value),
        }
    }
    if name.is_empty() || name.len() > MAX_SUBMODULE_NAME_BYTES {
        return Err(());
    }
    Ok(Some(name))
}

fn assign_key(read: &mut GitmodulesRead, current: Option<usize>, line: &str) -> Result<(), ()> {
    let Some((key, value)) = line.split_once('=') else {
        return Ok(());
    };
    let key = key.trim().to_ascii_lowercase();
    let Some(index) = current else {
        return Ok(());
    };
    let stanza = read.stanzas.get_mut(index).ok_or(())?;
    let value = config_value(value)?;
    if key == PATH_KEY {
        stanza.path = Some(value);
    } else if key == URL_KEY {
        stanza.url = Some(value);
    }
    Ok(())
}

fn config_value(raw: &str) -> Result<String, ()> {
    let mut value = String::new();
    let mut pending = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut characters = raw.chars();
    while let Some(current) = characters.next() {
        match current {
            '"' => {
                if started {
                    value.push_str(&pending);
                }
                pending.clear();
                quoted = !quoted;
                started = true;
            }
            '#' | ';' if !quoted => break,
            ' ' | '\t' if !quoted => {
                if started {
                    pending.push(current);
                }
            }
            _ => {
                value.push_str(&pending);
                pending.clear();
                let decoded = if current == '\\' {
                    match characters.next().ok_or(())? {
                        '"' => '"',
                        '\\' => '\\',
                        'n' => '\n',
                        't' => '\t',
                        'b' => '\u{8}',
                        _ => return Err(()),
                    }
                } else {
                    current
                };
                value.push(decoded);
                started = true;
            }
        }
    }
    if quoted {
        return Err(());
    }
    Ok(value)
}

pub(crate) fn sanitized_url(raw: &str) -> Result<SubmoduleUrl, SubmoduleIssueReason> {
    if raw.is_empty() || raw.len() > MAX_URL_BYTES || raw.chars().any(char::is_control) {
        return Err(SubmoduleIssueReason::UrlRejected);
    }
    if Path::new(raw).is_absolute() {
        return Ok(SubmoduleUrl {
            display: raw.to_string(),
            scheme: SubmoduleUrlScheme::File,
            redacted: false,
        });
    }
    let without_fragment = match raw.find(FRAGMENT_SEPARATOR) {
        Some(index) => &raw[..index],
        None => raw,
    };
    let trimmed = match without_fragment.find(QUERY_SEPARATOR) {
        Some(index) => &without_fragment[..index],
        None => without_fragment,
    };
    if trimmed.is_empty() {
        return Err(SubmoduleIssueReason::UrlRejected);
    }
    let scheme = url_scheme(trimmed).ok_or(SubmoduleIssueReason::UrlUnsupportedForm)?;
    if scp_hides_password(trimmed) {
        return Err(SubmoduleIssueReason::UrlRejected);
    }
    let display = if url_with_plain_ssh_login(trimmed) {
        trimmed.to_owned()
    } else {
        url_without_userinfo(trimmed)
    };
    if display.is_empty() {
        return Err(SubmoduleIssueReason::UrlRejected);
    }
    let redacted = trimmed.len() != raw.len() || display != trimmed;
    Ok(SubmoduleUrl { display, scheme, redacted })
}

fn url_scheme(url: &str) -> Option<SubmoduleUrlScheme> {
    if let Some((scheme, remainder)) = url.split_once(SCHEME_SEPARATOR) {
        if remainder.is_empty() {
            return None;
        }
        return match scheme.to_ascii_lowercase().as_str() {
            "https" => Some(SubmoduleUrlScheme::Https),
            "http" => Some(SubmoduleUrlScheme::Http),
            "ssh" => Some(SubmoduleUrlScheme::Ssh),
            "git" => Some(SubmoduleUrlScheme::Git),
            "file" => Some(SubmoduleUrlScheme::File),
            _ => None,
        };
    }
    if url.starts_with(CURRENT_DIR_PREFIX) || url.starts_with(PARENT_DIR_PREFIX) {
        return Some(SubmoduleUrlScheme::Relative);
    }
    if is_scp_like_remote_url(url) {
        return Some(SubmoduleUrlScheme::ScpLike);
    }
    None
}
