#[cfg(unix)]
use rustix::fs::{Mode, OFlags, open};
use shared_errors::SshConfigError as Error;
use shared_types::remote_connect::{MAX_SSH_CONFIG_HOSTS, SshConfigHost, SshConfigHosts};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Error>;

pub const MAX_FILE_BYTES: usize = 1_048_576;
const MAX_READ_BYTES: u64 = MAX_FILE_BYTES as u64 + 1;
pub const MAX_LINE_BYTES: usize = 8192;
const MAX_HOSTS: usize = MAX_SSH_CONFIG_HOSTS;
pub const MAX_INCLUDE_DEPTH: usize = 8;
pub const MAX_INCLUDE_FILES: usize = 64;
const WHOLE_FILE_LINE: usize = 0;
const CONFIG_FILE_NAME: &str = "config";
const SSH_DIRECTORY_NAME: &str = ".ssh";
const SSH_PATTERN_SEQUENCE: u8 = b'*';
const SSH_PATTERN_SINGLE: u8 = b'?';

enum ReadOutcome {
    Absent,
    Content(String),
}

struct StanzaBuilder {
    aliases: Vec<String>,
    hostname: Option<String>,
    user: Option<String>,
    port: Option<u16>,
}

struct ParseContext<'a> {
    home: &'a Path,
    ssh_dir: &'a Path,
}

struct ParseState {
    visited: HashSet<PathBuf>,
    remaining_includes: usize,
    hosts: Vec<SshConfigHost>,
}

pub fn list_ssh_config_hosts() -> Result<SshConfigHosts> {
    list_ssh_config_hosts_at(&home_directory()?)
}

pub fn list_ssh_config_hosts_at(home: &Path) -> Result<SshConfigHosts> {
    if !home.is_absolute() {
        return Err(Error::HomeUnresolved);
    }
    let ssh_dir = home.join(SSH_DIRECTORY_NAME);
    let config_path = ssh_dir.join(CONFIG_FILE_NAME);
    let context = ParseContext { home, ssh_dir: &ssh_dir };
    let mut state = ParseState {
        visited: HashSet::new(),
        remaining_includes: MAX_INCLUDE_FILES,
        hosts: Vec::new(),
    };
    if let ReadOutcome::Content(text) = read_capped(&config_path)? {
        state
            .visited
            .insert(fs::canonicalize(&config_path).map_err(|source| Error::Unreadable { source })?);
        let mut current = None;
        parse_lines(&context, &text, 0, &mut state, &mut current)?;
        flush(current, &mut state.hosts)?;
    }
    Ok(SshConfigHosts::new(state.hosts))
}

fn home_directory() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or(Error::HomeUnresolved)?;
    Ok(PathBuf::from(home))
}

#[cfg(unix)]
fn open_config(path: &Path) -> std::io::Result<fs::File> {
    open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())
        .map(fs::File::from)
        .map_err(std::io::Error::from)
}

#[cfg(not(unix))]
fn open_config(path: &Path) -> std::io::Result<fs::File> {
    fs::File::open(path)
}

fn read_capped(path: &Path) -> Result<ReadOutcome> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ReadOutcome::Absent);
        }
        Err(source) => return Err(Error::Unreadable { source }),
    };
    if !metadata.is_file() {
        return Err(Error::NonRegularFile);
    }
    if metadata.len() > MAX_FILE_BYTES as u64 {
        return Err(Error::TooLarge { maximum: MAX_FILE_BYTES });
    }
    let file = match open_config(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ReadOutcome::Absent);
        }
        Err(source) => return Err(Error::Unreadable { source }),
    };
    if !file.metadata().map_err(|source| Error::Unreadable { source })?.is_file() {
        return Err(Error::NonRegularFile);
    }
    let mut bytes = Vec::new();
    file.take(MAX_READ_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|source| Error::Unreadable { source })?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Error::TooLarge { maximum: MAX_FILE_BYTES });
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| Error::Malformed { line: WHOLE_FILE_LINE, reason: "not valid utf-8" })?;
    Ok(ReadOutcome::Content(text))
}

fn is_literal_alias(token: &str) -> bool {
    !token.is_empty()
        && !token.starts_with('!')
        && !token.bytes().any(|byte| matches!(byte, b'*' | b'?' | b'[' | b']'))
}

fn ssh_pattern_matches(pattern: &str, alias: &str) -> bool {
    let pattern = pattern.as_bytes();
    let alias = alias.as_bytes();
    let mut pattern_index = 0;
    let mut alias_index = 0;
    let mut sequence_pattern: Option<usize> = None;
    let mut sequence_alias = 0;
    while alias_index < alias.len() {
        let matched = pattern_index < pattern.len()
            && (pattern[pattern_index].eq_ignore_ascii_case(&alias[alias_index])
                || pattern[pattern_index] == SSH_PATTERN_SINGLE);
        if matched {
            pattern_index += 1;
            alias_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == SSH_PATTERN_SEQUENCE {
            sequence_pattern = Some(pattern_index);
            sequence_alias = alias_index;
            pattern_index += 1;
        } else if let Some(resume) = sequence_pattern {
            sequence_alias += 1;
            alias_index = sequence_alias;
            pattern_index = resume + 1;
        } else {
            return false;
        }
    }
    pattern[pattern_index..].iter().all(|byte| *byte == SSH_PATTERN_SEQUENCE)
}

fn is_excluded_by_negated_pattern(tokens: &[String], alias: &str) -> bool {
    tokens.iter().any(|token| {
        token.strip_prefix('!').is_some_and(|pattern| ssh_pattern_matches(pattern, alias))
    })
}

fn split_directive(trimmed: &str) -> (&str, &str) {
    match trimmed.find(|character: char| character.is_whitespace() || character == '=') {
        Some(boundary) => {
            let keyword = &trimmed[..boundary];
            let after = trimmed[boundary..].trim_start_matches(|character: char| {
                character.is_whitespace() || character == '='
            });
            (keyword, after)
        }
        None => (trimmed, ""),
    }
}

fn tokenize(rest: &str, line: usize) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut chars = rest.trim().chars().peekable();
    while chars.peek().is_some() {
        while chars.peek().is_some_and(|character| character.is_whitespace()) {
            chars.next();
        }
        let Some(&first) = chars.peek() else {
            break;
        };
        if first == '"' {
            chars.next();
            let mut token = String::new();
            let mut closed = false;
            for character in chars.by_ref() {
                if character == '"' {
                    closed = true;
                    break;
                }
                token.push(character);
            }
            if !closed {
                return Err(Error::Malformed { line, reason: "unterminated quoted value" });
            }
            tokens.push(token);
        } else {
            let mut token = String::new();
            while let Some(&character) = chars.peek() {
                if character.is_whitespace() {
                    break;
                }
                token.push(character);
                chars.next();
            }
            tokens.push(token);
        }
    }
    Ok(tokens)
}

fn single_value(rest: &str, line: usize, reason: &'static str) -> Result<String> {
    tokenize(rest, line)?.into_iter().next().ok_or(Error::Malformed { line, reason })
}

fn flush(builder: Option<StanzaBuilder>, hosts: &mut Vec<SshConfigHost>) -> Result<()> {
    let Some(builder) = builder else {
        return Ok(());
    };
    for alias in builder.aliases {
        if hosts.len() >= MAX_HOSTS {
            return Err(Error::TooManyHosts { maximum: MAX_HOSTS });
        }
        let hostname = builder.hostname.clone();
        let user = builder.user.clone();
        if SshConfigHost::is_valid(&alias, hostname.as_deref(), user.as_deref(), builder.port) {
            hosts.push(SshConfigHost { alias, hostname, user, port: builder.port });
        }
    }
    Ok(())
}

fn parse_lines(
    context: &ParseContext<'_>,
    text: &str,
    depth: usize,
    state: &mut ParseState,
    current: &mut Option<StanzaBuilder>,
) -> Result<()> {
    for (index, raw_line) in text.lines().enumerate() {
        let line = index + 1;
        if raw_line.len() > MAX_LINE_BYTES {
            return Err(Error::LineTooLong { line, maximum: MAX_LINE_BYTES });
        }
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (keyword, rest) = split_directive(trimmed);
        match keyword.to_ascii_lowercase().as_str() {
            "host" => {
                flush(current.take(), &mut state.hosts)?;
                let tokens = tokenize(rest, line)?;
                if tokens.is_empty() {
                    return Err(Error::Malformed { line, reason: "Host requires a pattern" });
                }
                let aliases = tokens
                    .iter()
                    .filter(|token| {
                        is_literal_alias(token) && !is_excluded_by_negated_pattern(&tokens, token)
                    })
                    .cloned()
                    .collect();
                *current = Some(StanzaBuilder { aliases, hostname: None, user: None, port: None });
            }
            "match" => {
                flush(current.take(), &mut state.hosts)?;
            }
            "hostname" => {
                if let Some(stanza) = current.as_mut() {
                    let value = single_value(rest, line, "HostName requires a value")?;
                    if stanza.hostname.is_none() {
                        stanza.hostname = Some(value);
                    }
                }
            }
            "user" => {
                if let Some(stanza) = current.as_mut() {
                    let value = single_value(rest, line, "User requires a value")?;
                    if stanza.user.is_none() {
                        stanza.user = Some(value);
                    }
                }
            }
            "port" => {
                if let Some(stanza) = current.as_mut() {
                    let value = single_value(rest, line, "Port requires a value")?;
                    if stanza.port.is_none() {
                        let parsed: u16 = value.parse().map_err(|_| Error::Malformed {
                            line,
                            reason: "Port is not a number",
                        })?;
                        stanza.port = Some(parsed);
                    }
                }
            }
            "include" => {
                let tokens = tokenize(rest, line)?;
                if tokens.is_empty() {
                    return Err(Error::Malformed { line, reason: "Include requires a path" });
                }
                for token in tokens {
                    process_include(context, &token, depth, line, state, current)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn resolve_include_path(context: &ParseContext<'_>, token: &str) -> Result<PathBuf> {
    let expanded = if let Some(rest) = token.strip_prefix("~/") {
        context.home.join(rest)
    } else if token == "~" {
        context.home.to_path_buf()
    } else {
        PathBuf::from(token)
    };
    if expanded.is_absolute() { Ok(expanded) } else { Ok(context.ssh_dir.join(expanded)) }
}

// NGG-272: Include globs (Host-style *?[]) are not expanded, only literal paths.
fn process_include(
    context: &ParseContext<'_>,
    token: &str,
    depth: usize,
    line: usize,
    state: &mut ParseState,
    current: &mut Option<StanzaBuilder>,
) -> Result<()> {
    if depth >= MAX_INCLUDE_DEPTH {
        return Err(Error::IncludeDepthExceeded { line, maximum: MAX_INCLUDE_DEPTH });
    }
    if token.bytes().any(|byte| matches!(byte, b'*' | b'?' | b'[' | b']')) {
        return Ok(());
    }
    let candidate = resolve_include_path(context, token)?;
    let canonical = match fs::canonicalize(&candidate) {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(Error::Unreadable { source }),
    };
    let ssh_dir_canonical =
        fs::canonicalize(context.ssh_dir).map_err(|source| Error::Unreadable { source })?;
    if !canonical.starts_with(&ssh_dir_canonical) {
        return Err(Error::IncludeEscapesSshDirectory { line });
    }
    if !state.visited.insert(canonical.clone()) {
        return Err(Error::IncludeCycle { line });
    }
    if state.remaining_includes == 0 {
        state.visited.remove(&canonical);
        return Err(Error::TooManyIncludes { maximum: MAX_INCLUDE_FILES });
    }
    state.remaining_includes -= 1;
    let outcome = read_capped(&canonical)?;
    let parsed = match outcome {
        ReadOutcome::Absent => Ok(()),
        ReadOutcome::Content(text) => parse_lines(context, &text, depth + 1, state, current),
    };
    state.visited.remove(&canonical);
    parsed
}
