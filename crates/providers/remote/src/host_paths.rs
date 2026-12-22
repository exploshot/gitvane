use crate::connection::transport;
use shared_errors::Result;
use shared_types::remote_catalog::RepositoryGrants;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::env::VarError;
use std::io::ErrorKind;
use std::path::Path;

const REDACTED_REPOSITORY: &str = "<repository>";
const REDACTED_HOME: &str = "<home>";
const REDACTED_HOST_PATH: &str = "<host-path>";
const REDACTED_WORKTREE: &str = "<worktree>";
const HOME_VARIABLE: &str = "HOME";
const PATH_SEPARATOR: char = '/';
const FILE_SCHEME: &str = "file://";

pub struct HostPaths {
    registered: BTreeSet<String>,
    worktree_roots: Vec<String>,
    roots: Vec<String>,
    homes: Vec<String>,
}

fn root_form(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(PATH_SEPARATOR);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn canonical_root(path: &str) -> Result<Option<String>> {
    match std::fs::canonicalize(path) {
        Ok(canonical) => {
            let text = canonical
                .into_os_string()
                .into_string()
                .map_err(|_| transport("host path is not valid UTF-8"))?;
            Ok(root_form(&text))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(transport("host path cannot be canonicalised")),
    }
}

fn quoted_form(text: &str, escape_non_ascii: bool) -> String {
    let mut quoted = String::with_capacity(text.len());
    let mut utf8 = [0; 4];
    for character in text.chars() {
        if !escape_non_ascii && !character.is_ascii() {
            quoted.push(character);
            continue;
        }
        for byte in character.encode_utf8(&mut utf8).bytes() {
            match byte {
                0x07 => quoted.push_str("\\a"),
                0x08 => quoted.push_str("\\b"),
                b'\t' => quoted.push_str("\\t"),
                b'\n' => quoted.push_str("\\n"),
                0x0b => quoted.push_str("\\v"),
                0x0c => quoted.push_str("\\f"),
                b'\r' => quoted.push_str("\\r"),
                b'"' | b'\\' => {
                    quoted.push('\\');
                    quoted.push(char::from(byte));
                }
                0x20..=0x7e => quoted.push(char::from(byte)),
                other => {
                    quoted.push('\\');
                    for shift in [6, 3, 0] {
                        quoted.push(char::from(b'0' + ((other >> shift) & 0o7)));
                    }
                }
            }
        }
    }
    quoted
}

fn longest_first(paths: &mut Vec<String>) {
    paths.sort_by(|left, right| {
        Reverse(left.len()).cmp(&Reverse(right.len())).then(left.cmp(right))
    });
    paths.dedup();
}

fn with_quoted_forms(paths: &[String]) -> Vec<String> {
    let mut needles = paths.to_vec();
    needles
        .extend(paths.iter().flat_map(|path| [quoted_form(path, true), quoted_form(path, false)]));
    longest_first(&mut needles);
    needles
}

fn continues_component(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == '-'
}

fn redact_path(text: &str, needle: &str, replacement: &str, strip_separator: bool) -> String {
    let mut redacted = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, _) in text.match_indices(needle) {
        let end = start + needle.len();
        let next = text[end..].chars().next();
        if next.is_some_and(continues_component) {
            continue;
        }
        redacted.push_str(&text[cursor..start]);
        if strip_separator && next == Some(PATH_SEPARATOR) {
            cursor = end + PATH_SEPARATOR.len_utf8();
        } else {
            redacted.push_str(replacement);
            cursor = end;
        }
    }
    redacted.push_str(&text[cursor..]);
    redacted
}

fn redact_unknown_paths(text: &str) -> String {
    let mut redacted = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    let mut previous = None;
    while let Some(character) = characters.next() {
        if character == PATH_SEPARATOR
            && previous.is_none_or(|before: char| {
                before.is_whitespace()
                    || matches!(before, '\'' | '"' | '(' | '[' | '=')
                    || (before == ':' && characters.peek() != Some(&PATH_SEPARATOR))
                    || redacted.ends_with(FILE_SCHEME)
            })
        {
            redacted.push_str(REDACTED_HOST_PATH);
            let quote = previous.filter(|before| matches!(before, '\'' | '"'));
            let mut escaped = false;
            while let Some(&next) = characters.peek() {
                if !escaped
                    && (quote == Some(next)
                        || (quote.is_none()
                            && (next.is_whitespace()
                                || matches!(next, '\'' | '"' | ';' | ')' | ']' | ','))))
                {
                    break;
                }
                characters.next();
                escaped = !escaped && next == '\\';
            }
        } else {
            redacted.push(character);
        }
        previous = Some(character);
    }
    redacted
}

fn host_homes() -> Result<Vec<String>> {
    match std::env::var(HOME_VARIABLE) {
        Ok(home) => Ok(root_form(&home).into_iter().chain(canonical_root(&home)?).collect()),
        Err(VarError::NotPresent) => Ok(Vec::new()),
        Err(VarError::NotUnicode(_)) => Err(transport("host home is not valid UTF-8")),
    }
}

impl HostPaths {
    pub(crate) fn from_catalog(catalog: &RepositoryGrants) -> Result<Self> {
        let mut paths = Self::for_roots([])?;
        paths.refresh(catalog)?;
        Ok(paths)
    }

    pub fn for_roots<'a>(roots: impl IntoIterator<Item = &'a str>) -> Result<Self> {
        let mut paths = Self {
            registered: BTreeSet::new(),
            worktree_roots: Vec::new(),
            roots: Vec::new(),
            homes: with_quoted_forms(&host_homes()?),
        };
        paths.register(roots)?;
        Ok(paths)
    }

    pub(crate) fn refresh(&mut self, catalog: &RepositoryGrants) -> Result<()> {
        self.register(catalog.repositories.iter().map(|granted| granted.repository_path.as_str()))
    }

    fn register<'a>(&mut self, roots: impl IntoIterator<Item = &'a str>) -> Result<()> {
        let mut grew = false;
        for path in roots {
            if self.registered.contains(path) {
                continue;
            }
            let canonical = canonical_root(path)?;
            if canonical.is_some() {
                self.registered.insert(path.to_owned());
            }
            self.worktree_roots.extend(root_form(path).into_iter().chain(canonical));
            grew = true;
        }
        if grew {
            longest_first(&mut self.worktree_roots);
            self.roots = with_quoted_forms(&self.worktree_roots);
        }
        Ok(())
    }

    pub(crate) fn longest_needle_bytes(&self) -> usize {
        self.roots.iter().chain(&self.homes).map(String::len).fold(0, usize::max)
    }

    pub fn redact(&self, text: &str) -> String {
        let mut redacted = text.to_owned();
        for root in &self.roots {
            redacted = redact_path(&redacted, root, REDACTED_REPOSITORY, true);
        }
        for home in &self.homes {
            redacted = redact_path(&redacted, home, REDACTED_HOME, false);
        }
        redact_unknown_paths(&redacted)
    }

    pub(crate) fn relative_worktree(&self, worktree: &str) -> String {
        let path = Path::new(worktree);
        let below_root = self
            .worktree_roots
            .iter()
            .find_map(|root| path.strip_prefix(root).ok())
            .filter(|relative| !relative.as_os_str().is_empty());
        match below_root.or_else(|| path.file_name().map(Path::new)).and_then(Path::to_str) {
            Some(shown) => shown.to_owned(),
            None => REDACTED_WORKTREE.to_owned(),
        }
    }
}
