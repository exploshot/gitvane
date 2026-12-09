use crate::connection::transport;
use shared_errors::Result;
use shared_types::remote_catalog::RepositoryGrants;
use std::cmp::Reverse;
use std::env::VarError;
use std::path::Path;

const REDACTED_REPOSITORY: &str = "<repository>";
const REDACTED_HOME: &str = "<home>";
const REDACTED_WORKTREE: &str = "<worktree>";
const HOME_VARIABLE: &str = "HOME";
const PATH_SEPARATOR: char = '/';

pub(crate) struct HostPaths {
    roots: Vec<String>,
    homes: Vec<String>,
}

fn root_form(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(PATH_SEPARATOR);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn canonical_root(path: &str) -> Option<String> {
    std::fs::canonicalize(path)
        .ok()
        .and_then(|canonical| canonical.into_os_string().into_string().ok())
        .and_then(|text| root_form(&text))
}

fn quoted_form(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'"' | b'\\' => {
                quoted.push('\\');
                quoted.push(char::from(byte));
            }
            0x20..=0x7e => quoted.push(char::from(byte)),
            other => quoted.push_str(&format!("\\{other:03o}")),
        }
    }
    quoted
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

fn host_homes() -> Result<Vec<String>> {
    match std::env::var(HOME_VARIABLE) {
        Ok(home) => Ok(root_form(&home).into_iter().chain(canonical_root(&home)).collect()),
        Err(VarError::NotPresent) => Ok(Vec::new()),
        Err(VarError::NotUnicode(_)) => Err(transport("host home is not valid UTF-8")),
    }
}

impl HostPaths {
    pub(crate) fn from_catalog(catalog: &RepositoryGrants) -> Result<Self> {
        let mut roots = Vec::new();
        for repository in &catalog.repositories {
            roots.extend(root_form(&repository.repository_path));
            roots.extend(canonical_root(&repository.repository_path));
        }
        let quoted: Vec<String> = roots
            .iter()
            .map(|root| quoted_form(root))
            .filter(|form| !roots.contains(form))
            .collect();
        roots.extend(quoted);
        roots.sort_by(|left, right| {
            Reverse(left.len()).cmp(&Reverse(right.len())).then(left.cmp(right))
        });
        roots.dedup();
        let mut homes = host_homes()?;
        homes.sort_by(|left, right| {
            Reverse(left.len()).cmp(&Reverse(right.len())).then(left.cmp(right))
        });
        homes.dedup();
        Ok(Self { roots, homes })
    }

    pub(crate) fn longest_needle_bytes(&self) -> usize {
        self.roots.iter().chain(&self.homes).map(String::len).fold(0, usize::max)
    }

    pub(crate) fn redact(&self, text: &str) -> String {
        let mut redacted = text.to_owned();
        for root in &self.roots {
            redacted = redact_path(&redacted, root, REDACTED_REPOSITORY, true);
        }
        for home in &self.homes {
            redacted = redact_path(&redacted, home, REDACTED_HOME, false);
        }
        redacted
    }

    pub(crate) fn relative_worktree(&self, worktree: &str) -> String {
        let path = Path::new(worktree);
        let below_root = self
            .roots
            .iter()
            .find_map(|root| path.strip_prefix(root).ok())
            .filter(|relative| !relative.as_os_str().is_empty());
        match below_root.or_else(|| path.file_name().map(Path::new)).and_then(Path::to_str) {
            Some(shown) => shown.to_owned(),
            None => REDACTED_WORKTREE.to_owned(),
        }
    }
}
