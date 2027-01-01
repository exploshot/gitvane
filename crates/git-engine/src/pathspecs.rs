use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{AttrCheckFlags, AttrValue, Repository};
use shared_errors::Error;

use crate::repository::git_err;
use crate::validation::{
    PATHSPEC_MAGIC_CLOSE, PATHSPEC_MAGIC_MARKER, PATHSPEC_MAGIC_OPEN, short_magic_word,
    split_pathspec_magic, validated_pathspec,
};
use crate::wildmatch::{WildOptions, has_wildcard, same_bytes, wildmatch};

const OPERATION: &str = "pathspec";
const PATHSPEC_MAGIC_SEPARATOR: char = ',';
const PATHSPEC_TOP_WORD: &str = "top";
const LITERAL_WORD: &str = "literal";
const GLOB_WORD: &str = "glob";
const FOLD_WORD: &str = "icase";
const EXCLUDE_WORD: &str = "exclude";
const ATTRIBUTE_WORD: &str = "attr:";
const IDENTITY_WITH_MAGIC: &str = "an identity-encoded path cannot carry pathspec magic";
const LITERAL_GLOB: &str = "'literal' and 'glob' cannot be combined";
const SEPARATOR: u8 = b'/';
const LONG_MAGIC_PREFIX: &str = ":(";
const SHORT_MAGIC_END: char = ':';
const RESERVED_SHORT_MAGIC: &str = "\"#%&',-;<=>@_`~";
const UNSUPPORTED_MAGIC: &str = "unsupported pathspec magic";

pub fn refuse_unsupported_magic(raw: &str) -> Result<(), Error> {
    let (magic, body) = split_pathspec_magic(raw);
    let unclosed = magic.is_empty() && raw.starts_with(LONG_MAGIC_PREFIX);
    let short = !magic.is_empty()
        && !magic.starts_with(LONG_MAGIC_PREFIX)
        && !(magic.len() > 1 && magic.ends_with(SHORT_MAGIC_END));
    let reserved = short && body.starts_with(|first: char| RESERVED_SHORT_MAGIC.contains(first));
    if unclosed || reserved {
        return Err(Error::Git {
            operation: OPERATION,
            detail: format!("{raw}: {UNSUPPORTED_MAGIC}"),
        });
    }
    Ok(())
}

pub(crate) struct PathspecSet(Vec<Pathspec>);

impl PathspecSet {
    pub(crate) fn parse(pathspecs: &[String]) -> Result<Self, Error> {
        pathspecs.iter().map(|raw| Pathspec::parse(raw)).collect::<Result<Vec<_>, _>>().map(Self)
    }

    pub(crate) fn selects(&self, repo: &Repository, path: &[u8]) -> Result<bool, Error> {
        let mut included = self.0.iter().all(Pathspec::is_exclusion);
        for spec in &self.0 {
            if spec.matches(repo, path)? {
                if spec.is_exclusion() {
                    return Ok(false);
                }
                included = true;
            }
        }
        Ok(included)
    }
}

#[derive(Default)]
pub(crate) struct Pathspec {
    pub(crate) raw: String,
    text: Vec<u8>,
    literal: bool,
    glob: bool,
    fold_case: bool,
    exclude: bool,
    attributes: Vec<AttributeRule>,
}

struct AttributeRule {
    name: String,
    wanted: Wanted,
}

enum Wanted {
    Set,
    Unset,
    Unspecified,
    Value(String),
}

impl AttributeRule {
    fn parse(rule: &str) -> Self {
        let (name, wanted) = if let Some(name) = rule.strip_prefix('!') {
            (name, Wanted::Unspecified)
        } else if let Some(name) = rule.strip_prefix('-') {
            (name, Wanted::Unset)
        } else if let Some((name, value)) = rule.split_once('=') {
            (name, Wanted::Value(value.to_owned()))
        } else {
            (rule, Wanted::Set)
        };
        Self { name: name.to_owned(), wanted }
    }

    fn holds(&self, repo: &Repository, path: &[u8]) -> Result<bool, Error> {
        let path = Path::new(OsStr::from_bytes(path));
        let value = repo
            .get_attr_bytes(path, &self.name, AttrCheckFlags::FILE_THEN_INDEX)
            .map_err(|error| git_err(OPERATION, error))?;
        Ok(match (AttrValue::from_bytes(value), &self.wanted) {
            (AttrValue::True, Wanted::Set)
            | (AttrValue::False, Wanted::Unset)
            | (AttrValue::Unspecified, Wanted::Unspecified) => true,
            (AttrValue::String(value), Wanted::Value(wanted)) => value == wanted,
            _ => false,
        })
    }
}

impl Pathspec {
    pub(crate) fn literal(raw: &str, path: &Path) -> Self {
        Self {
            raw: raw.to_owned(),
            text: path.as_os_str().as_bytes().to_vec(),
            literal: true,
            ..Self::default()
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self, Error> {
        refuse_unsupported_magic(raw)?;
        let validated = validated_pathspec(raw)?;
        let (magic, body) = split_pathspec_magic(raw);
        let text = validated[magic.len()..].to_vec();
        let is_identity = !text.is_empty() && text != body.as_bytes();
        if is_identity && !magic.is_empty() {
            return Err(Error::Validation { reason: IDENTITY_WITH_MAGIC.to_owned() });
        }
        let mut spec = Self { raw: raw.to_owned(), text, literal: is_identity, ..Self::default() };
        let refused =
            |reason: &str| Error::Git { operation: OPERATION, detail: format!("{raw}: {reason}") };
        for word in magic_words(magic) {
            match word {
                "" | PATHSPEC_TOP_WORD => {}
                LITERAL_WORD => spec.literal = true,
                GLOB_WORD => spec.glob = true,
                FOLD_WORD => spec.fold_case = true,
                EXCLUDE_WORD => spec.exclude = true,
                word => match word.strip_prefix(ATTRIBUTE_WORD) {
                    Some(rules) => {
                        spec.attributes.extend(rules.split_whitespace().map(AttributeRule::parse))
                    }
                    None => {
                        return Err(refused(&format!("'{word}' is not a pathspec magic word")));
                    }
                },
            }
        }
        if spec.literal && spec.glob {
            return Err(refused(LITERAL_GLOB));
        }
        Ok(spec)
    }

    pub(crate) fn normalize(
        &mut self,
        name: impl FnOnce(Vec<u8>) -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        self.text = name(std::mem::take(&mut self.text))?;
        Ok(())
    }

    pub(crate) fn text(&self) -> &[u8] {
        &self.text
    }

    pub(crate) fn fixed_prefix(&self) -> &[u8] {
        if self.literal {
            return &self.text;
        }
        match self.text.iter().position(|byte| has_wildcard(&[*byte])) {
            Some(end) => &self.text[..end],
            None => &self.text,
        }
    }

    pub(crate) fn is_exclusion(&self) -> bool {
        self.exclude
    }

    pub(crate) fn names_one_path(&self) -> bool {
        !self.text.is_empty()
            && !self.exclude
            && !self.fold_case
            && self.attributes.is_empty()
            && (self.literal || !has_wildcard(&self.text))
    }

    pub(crate) fn must_match(&self) -> bool {
        !self.text.is_empty() && (self.glob || self.fold_case)
    }

    pub(crate) fn matches(&self, repo: &Repository, path: &[u8]) -> Result<bool, Error> {
        if !self.covers(path) {
            return Ok(false);
        }
        for attribute in &self.attributes {
            if !attribute.holds(repo, path)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn covers(&self, path: &[u8]) -> bool {
        if self.text.is_empty() {
            return true;
        }
        let (path, is_directory) = match path.strip_suffix(&[SEPARATOR]) {
            Some(path) => (path, true),
            None => (path, false),
        };
        let (named, wants_directory) = match self.text.strip_suffix(&[SEPARATOR]) {
            Some(named) => (named, true),
            None => (self.text.as_slice(), false),
        };
        if same_bytes(named, path, self.fold_case) {
            return is_directory || !wants_directory;
        }
        let below = path.get(named.len()) == Some(&SEPARATOR)
            && same_bytes(named, &path[..named.len()], self.fold_case);
        below
            || (!self.literal
                && has_wildcard(&self.text)
                && wildmatch(
                    &self.text,
                    path,
                    WildOptions { path_name: self.glob, fold_case: self.fold_case },
                ))
    }
}

fn magic_words(magic: &str) -> Vec<&str> {
    let list = magic
        .strip_prefix(PATHSPEC_MAGIC_MARKER)
        .and_then(|rest| rest.strip_prefix(PATHSPEC_MAGIC_OPEN))
        .and_then(|rest| rest.strip_suffix(PATHSPEC_MAGIC_CLOSE));
    match list {
        Some(list) => list.split(PATHSPEC_MAGIC_SEPARATOR).collect(),
        None => magic.bytes().filter_map(short_magic_word).collect(),
    }
}

pub fn rooted_pathspec_magic(magic: &str) -> Option<String> {
    let words = magic_words(magic);
    if words.contains(&PATHSPEC_TOP_WORD) {
        return None;
    }
    let rooted: Vec<&str> = std::iter::once(PATHSPEC_TOP_WORD).chain(words).collect();
    let separator = PATHSPEC_MAGIC_SEPARATOR.to_string();
    Some(format!(
        "{PATHSPEC_MAGIC_MARKER}{PATHSPEC_MAGIC_OPEN}{}{PATHSPEC_MAGIC_CLOSE}",
        rooted.join(&separator)
    ))
}
