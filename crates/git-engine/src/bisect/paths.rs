use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{AttrCheckFlags, AttrValue, Pathspec, PathspecFlags, Repository, Tree};
use regex::bytes::{Regex, RegexBuilder};
use shared_errors::Error;

use super::read::READ_OPERATION;
use crate::repository::git_err;

pub(super) struct Paths(Vec<Pattern>);

struct Pattern {
    matcher: Matcher,
    exclude: bool,
    icase: bool,
    attributes: Vec<String>,
}

enum Matcher {
    Literal(Vec<u8>),
    Wildcard(Pathspec),
    Glob(Regex),
}

impl Paths {
    pub(super) fn new(paths: &[String]) -> Result<Self, Error> {
        paths.iter().map(|path| Pattern::new(path)).collect::<Result<Vec<_>, _>>().map(Self)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn changed(
        &self,
        repo: &Repository,
        old: Option<&Tree<'_>>,
        new: &Tree<'_>,
    ) -> Result<bool, Error> {
        let diff = repo
            .diff_tree_to_tree(old, Some(new), None)
            .map_err(|error| git_err(READ_OPERATION, error))?;
        for delta in diff.deltas() {
            for file in [delta.old_file(), delta.new_file()] {
                if let Some(path) = file.path()
                    && self.matches(repo, path)?
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn matches(&self, repo: &Repository, path: &Path) -> Result<bool, Error> {
        let mut included = self.0.iter().all(|pattern| pattern.exclude);
        for pattern in &self.0 {
            if pattern.matches(repo, path)? {
                if pattern.exclude {
                    return Ok(false);
                }
                included = true;
            }
        }
        Ok(included)
    }
}

impl Pattern {
    fn new(raw: &str) -> Result<Self, Error> {
        let (magic, body) = crate::validation::split_pathspec_magic(raw);
        if raw.starts_with(":(") && magic.is_empty() {
            return Err(invalid(raw));
        }
        let mut exclude = false;
        let mut icase = false;
        let mut literal = false;
        let mut glob = false;
        let mut attributes = Vec::new();
        let words = if let Some(long) = magic.strip_prefix(":(") {
            long.strip_suffix(')')
                .ok_or_else(|| invalid(raw))?
                .split(',')
                .map(str::to_owned)
                .collect::<Vec<_>>()
        } else {
            magic
                .bytes()
                .filter(|byte| *byte != b':')
                .map(|flag| {
                    crate::validation::short_magic_word(flag)
                        .map(str::to_owned)
                        .ok_or_else(|| invalid(raw))
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        for word in words {
            match word.as_str() {
                "top" | "" => {}
                "literal" => literal = true,
                "glob" => glob = true,
                "icase" => icase = true,
                "exclude" => exclude = true,
                other => {
                    let value = other.strip_prefix("attr:").ok_or_else(|| invalid(raw))?;
                    attributes.extend(value.split_whitespace().map(str::to_owned));
                }
            }
        }
        if literal && glob {
            return Err(invalid(raw));
        }
        if body.as_bytes().contains(&0) {
            return Err(invalid(raw));
        }
        let mut components = Vec::new();
        for part in body.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    components.pop().ok_or_else(|| invalid(raw))?;
                }
                part => components.push(part),
            }
        }
        if body.starts_with('/') {
            return Err(invalid(raw));
        }
        let body = components.join("/");
        let matcher = if literal || body.is_empty() {
            Matcher::Literal(body.into_bytes())
        } else if glob {
            Matcher::Glob(glob_regex(&body, icase)?)
        } else {
            let body = if body.starts_with(['!', '#']) { format!("\\{body}") } else { body };
            Matcher::Wildcard(
                Pathspec::new([body]).map_err(|error| git_err(READ_OPERATION, error))?,
            )
        };
        Ok(Self { matcher, exclude, icase, attributes })
    }

    fn matches(&self, repo: &Repository, path: &Path) -> Result<bool, Error> {
        let bytes = path.as_os_str().as_bytes();
        let matched = match &self.matcher {
            Matcher::Literal(literal) => {
                literal.is_empty()
                    || (bytes.len() >= literal.len()
                        && (if self.icase {
                            bytes[..literal.len()].eq_ignore_ascii_case(literal)
                        } else {
                            bytes.starts_with(literal)
                        })
                        && (bytes.len() == literal.len() || bytes[literal.len()] == b'/'))
            }
            Matcher::Wildcard(spec) => spec.matches_path(
                path,
                if self.icase { PathspecFlags::IGNORE_CASE } else { PathspecFlags::USE_CASE },
            ),
            Matcher::Glob(pattern) => pattern.is_match(bytes),
        };
        if !matched {
            return Ok(false);
        }
        for requirement in &self.attributes {
            let (name, wanted) = if let Some(name) = requirement.strip_prefix('-') {
                (name, AttrValue::False)
            } else if let Some(name) = requirement.strip_prefix('!') {
                (name, AttrValue::Unspecified)
            } else if let Some((name, value)) = requirement.split_once('=') {
                (name, AttrValue::String(value))
            } else {
                (requirement.as_str(), AttrValue::True)
            };
            if name.is_empty() {
                return Err(invalid(requirement));
            }
            let actual = repo
                .get_attr_bytes(path, name, AttrCheckFlags::FILE_THEN_INDEX)
                .map_err(|error| git_err(READ_OPERATION, error))?;
            if AttrValue::from_bytes(actual) != wanted {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn glob_regex(pattern: &str, icase: bool) -> Result<Regex, Error> {
    let mut expression = String::from("^");
    let mut characters = pattern.chars().peekable();
    let mut component_start = true;
    while let Some(character) = characters.next() {
        match character {
            '*' if characters.peek() == Some(&'*') => {
                characters.next();
                if !component_start || characters.peek().is_some_and(|next| *next != '/') {
                    return Err(invalid(pattern));
                }
                if characters.next().is_some() {
                    expression.push_str("(?:.*/)?");
                } else {
                    expression.push_str(".*");
                }
                component_start = true;
                continue;
            }
            '*' => expression.push_str("[^/]*"),
            '?' => expression.push_str("[^/]"),
            '[' => {
                expression.push_str("[[");
                if characters.peek() == Some(&'!') {
                    characters.next();
                    expression.push('^');
                }
                let mut closed = false;
                let mut first = true;
                while let Some(next) = characters.next() {
                    if next == '[' && characters.peek() == Some(&':') {
                        expression.push('[');
                        for next in characters.by_ref() {
                            expression.push(next);
                            if next == ']' {
                                break;
                            }
                        }
                    } else {
                        expression.push(next);
                        if next == ']' && !first {
                            closed = true;
                            break;
                        }
                    }
                    first = false;
                }
                if !closed {
                    return Err(invalid(pattern));
                }
                expression.push_str("&&[^/]]");
            }
            '\\' => {
                let next = characters.next().ok_or_else(|| invalid(pattern))?;
                expression.push_str(&regex::escape(&next.to_string()));
            }
            other => expression.push_str(&regex::escape(&other.to_string())),
        }
        component_start = character == '/';
    }
    expression.push_str("(?:/.*)?$");
    RegexBuilder::new(&expression)
        .unicode(false)
        .case_insensitive(icase)
        .dot_matches_new_line(true)
        .build()
        .map_err(|_| invalid(pattern))
}

fn invalid(pattern: &str) -> Error {
    Error::Validation { reason: format!("invalid bisect pathspec: {pattern}") }
}
