use std::collections::BTreeMap;

use glob::{MatchOptions, Pattern};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::WorkingFileRead;
use shared_types::provider::ProviderKind;
use shared_types::repository_insights::OwnershipGapUnavailability::{Limited, SyntaxUnknown};
use shared_types::repository_insights::{OwnershipGapDirectory, OwnershipGapFile, OwnershipGaps};

use crate::file_hotspots::{FileHotspot, FileHotspots};

const GITHUB_CODEOWNERS_PATHS: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];
const GITLAB_CODEOWNERS_PATHS: [&str; 3] = ["CODEOWNERS", "docs/CODEOWNERS", ".gitlab/CODEOWNERS"];
const MAX_CODEOWNERS_BYTES: usize = 3 * 1024 * 1024;
const MAX_CODEOWNERS_RULES: usize = 10_000;
const MAX_GLOBSTAR_VARIANTS: usize = 16;
const CACHE_KEY_VERSION: u8 = 3;
const GITHUB_CACHE_KIND: u8 = 1;
const GITLAB_CACHE_KIND: u8 = 2;
const DIRECTORY_SEPARATOR: char = '/';
const ROOT_GLOBSTAR: &str = "**/";
const INNER_GLOBSTAR: &str = "/**/";
pub(crate) const UNAVAILABLE_REPOSITORY: &str = "repository is unavailable";
const UNAVAILABLE_CODEOWNERS: &str = "CODEOWNERS cannot be read";
const CODEOWNERS_TOO_LARGE: &str = "CODEOWNERS exceeds the analysis limit";
const CODEOWNERS_RULE_LIMIT: &str = "CODEOWNERS has too many rules";
const CODEOWNERS_PATTERN_LIMIT: &str = "CODEOWNERS pattern has too many globstars";
const OWNER_GAP_COUNT_OVERFLOW: &str = "ownership gap directory count overflowed";
const OWNER_GAP_CACHE_KEY_INVALID: &str = "ownership gap cache key cannot be encoded";
const INVALID_HOTSPOT_PATH: &str = "hotspot file path is invalid";
const GITHUB_USERNAME_MAX_LENGTH: usize = 39;
const GITHUB_MANAGED_USER_SEPARATOR: char = '_';
const GITHUB_SHORTCODE_LENGTH: std::ops::RangeInclusive<usize> = 3..=8;
const GITLAB_OWNER_ROLES: [&str; 6] =
    ["developer", "developers", "maintainer", "maintainers", "owner", "owners"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeownersSyntax {
    GitHub,
    GitLab,
}

struct Rule {
    patterns: Vec<Pattern>,
    anchored: bool,
    match_directories: bool,
    section: String,
    covered: bool,
    excluded: bool,
}

pub struct Codeowners {
    syntax: CodeownersSyntax,
    rules: Vec<Rule>,
}

struct Source {
    path: String,
    content: String,
}

enum SourceRead {
    Found(Source),
    Missing,
    Unavailable(&'static str),
    RepositoryUnavailable,
}

pub(crate) fn codeowners_paths(kind: ProviderKind) -> &'static [&'static str] {
    match kind {
        ProviderKind::GitHub => &GITHUB_CODEOWNERS_PATHS,
        ProviderKind::GitLab => &GITLAB_CODEOWNERS_PATHS,
        ProviderKind::Forgejo => &[],
    }
}

fn invalid(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn section_header(line: &str) -> Option<(String, bool)> {
    let header = line.strip_prefix('^').map_or(line, |value| value);
    let remaining = header.strip_prefix('[')?;
    let (name, rest) = remaining.split_once(']')?;
    if name.is_empty() {
        return None;
    }
    let defaults =
        rest.split_whitespace().any(|field| owner_token(CodeownersSyntax::GitLab, field));
    Some((name.to_ascii_lowercase(), defaults))
}

fn owner_token(syntax: CodeownersSyntax, value: &str) -> bool {
    match value.split_once('@') {
        Some(("", handle)) => match (syntax, handle.strip_prefix('@')) {
            (CodeownersSyntax::GitLab, Some(role)) => {
                GITLAB_OWNER_ROLES.iter().any(|known| role.eq_ignore_ascii_case(known))
            }
            _ => owner_handle(syntax, handle),
        },
        Some((local, domain)) => {
            !local.is_empty()
                && domain.split('.').count() > 1
                && domain.split('.').all(domain_label)
        }
        None => false,
    }
}

fn owner_handle(syntax: CodeownersSyntax, handle: &str) -> bool {
    match syntax {
        CodeownersSyntax::GitHub => match handle.split_once('/') {
            Some((organization, team)) => github_username(organization) && github_team_slug(team),
            None => github_username(handle),
        },
        CodeownersSyntax::GitLab => handle.split('/').all(gitlab_segment),
    }
}

fn github_username(segment: &str) -> bool {
    match segment.split_once(GITHUB_MANAGED_USER_SEPARATOR) {
        Some((login, shortcode)) => {
            segment.len() <= GITHUB_USERNAME_MAX_LENGTH
                && github_login(login)
                && GITHUB_SHORTCODE_LENGTH.contains(&shortcode.len())
                && shortcode.chars().all(|character| character.is_ascii_alphanumeric())
        }
        None => github_login(segment),
    }
}

fn github_login(login: &str) -> bool {
    login.len() <= GITHUB_USERNAME_MAX_LENGTH
        && login.split('-').all(|part| !part.is_empty())
        && login.chars().all(|character| character.is_ascii_alphanumeric() || character == '-')
}

fn github_team_slug(segment: &str) -> bool {
    segment.chars().next().is_some_and(|first| first.is_ascii_alphanumeric())
        && segment
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

fn gitlab_segment(segment: &str) -> bool {
    segment.chars().next().is_some_and(|first| first.is_ascii_alphanumeric())
        && segment.chars().last().is_some_and(|last| last.is_ascii_alphanumeric())
        && segment.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
}

fn domain_label(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.chars().all(|character| character.is_ascii_alphanumeric() || character == '-')
}

fn pattern_variants(normalized: &str) -> Result<Vec<Pattern>> {
    let mut variants = vec![normalized.to_owned()];
    let mut index = 0;
    while index < variants.len() {
        let current = variants[index].clone();
        let mut candidates = Vec::new();
        if let Some(suffix) = current.strip_prefix(ROOT_GLOBSTAR) {
            candidates.push(suffix.to_owned());
        }
        for (position, _) in current.match_indices(INNER_GLOBSTAR) {
            candidates.push(format!(
                "{}/{}",
                &current[..position],
                &current[position + INNER_GLOBSTAR.len()..]
            ));
        }
        for candidate in candidates {
            if !variants.contains(&candidate) {
                variants.push(candidate);
                if variants.len() > MAX_GLOBSTAR_VARIANTS {
                    return Err(invalid(CODEOWNERS_PATTERN_LIMIT));
                }
            }
        }
        index += 1;
    }
    variants
        .into_iter()
        .map(|pattern| {
            Pattern::new(&pattern).map_err(|error| Error::Validation {
                reason: format!("invalid CODEOWNERS pattern: {error}"),
            })
        })
        .collect()
}

fn fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\\' && characters.peek().is_some_and(|next| next.is_whitespace()) {
            if let Some(escaped) = characters.next() {
                field.push(escaped);
            }
        } else if character.is_whitespace() {
            if !field.is_empty() {
                fields.push(std::mem::take(&mut field));
            }
        } else {
            field.push(character);
        }
    }
    if !field.is_empty() {
        fields.push(field);
    }
    fields
}

impl Codeowners {
    pub fn parse(content: &str, syntax: CodeownersSyntax) -> Result<Self> {
        if content.len() > MAX_CODEOWNERS_BYTES {
            return Err(invalid(CODEOWNERS_TOO_LARGE));
        }
        let mut rules = Vec::new();
        let mut section = String::new();
        let mut defaults = false;
        for line in content.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if syntax == CodeownersSyntax::GitLab
                && let Some((name, section_defaults)) = section_header(line)
            {
                section = name;
                defaults = section_defaults;
                continue;
            }
            let fields = fields(line);
            let mut fields = fields.iter().map(String::as_str);
            let raw_pattern = fields.next().ok_or_else(|| invalid(UNAVAILABLE_CODEOWNERS))?;
            if syntax == CodeownersSyntax::GitHub
                && (raw_pattern.starts_with('!')
                    || raw_pattern.starts_with("\\#")
                    || raw_pattern.contains('[')
                    || raw_pattern.contains(']'))
            {
                continue;
            }
            let excluded = syntax == CodeownersSyntax::GitLab && raw_pattern.starts_with('!');
            let raw_pattern = if excluded {
                raw_pattern.strip_prefix('!').ok_or_else(|| invalid(UNAVAILABLE_CODEOWNERS))?
            } else {
                raw_pattern
            };
            let directory = raw_pattern.ends_with('/');
            let normalized = raw_pattern.trim_start_matches('/').trim_end_matches('/');
            let anchored = raw_pattern.starts_with('/')
                || syntax == CodeownersSyntax::GitHub
                    && normalized.contains('/')
                    && !normalized.starts_with("**/");
            if normalized.is_empty() || normalized.split('/').any(|part| part == "..") {
                continue;
            }
            let patterns = pattern_variants(normalized)?;
            let last =
                normalized.rsplit('/').next().ok_or_else(|| invalid(UNAVAILABLE_CODEOWNERS))?;
            let match_directories = directory || !last.contains('*') && !last.contains('?');
            let explicit_owner = match syntax {
                CodeownersSyntax::GitHub => {
                    let owners: Vec<&str> =
                        fields.take_while(|field| !field.starts_with('#')).collect();
                    if !owners.iter().all(|field| owner_token(syntax, field)) {
                        continue;
                    }
                    !owners.is_empty()
                }
                CodeownersSyntax::GitLab => fields.any(|field| owner_token(syntax, field)),
            };
            let covered =
                !excluded && (explicit_owner || syntax == CodeownersSyntax::GitLab && defaults);
            rules.push(Rule {
                patterns,
                anchored,
                match_directories,
                section: section.clone(),
                covered,
                excluded,
            });
            if rules.len() > MAX_CODEOWNERS_RULES {
                return Err(invalid(CODEOWNERS_RULE_LIMIT));
            }
        }
        Ok(Self { syntax, rules })
    }

    pub fn covers(&self, path: &str) -> bool {
        match self.syntax {
            CodeownersSyntax::GitHub => {
                let mut covered = false;
                for rule in &self.rules {
                    if rule.matches(path) {
                        covered = rule.covered;
                    }
                }
                covered
            }
            CodeownersSyntax::GitLab => {
                let mut sections = BTreeMap::<&str, (bool, bool)>::new();
                for rule in &self.rules {
                    let state = sections.entry(&rule.section).or_default();
                    if !state.1 && rule.matches(path) {
                        if rule.excluded {
                            *state = (false, true);
                        } else {
                            state.0 = rule.covered;
                        }
                    }
                }
                sections.values().any(|(covered, _)| *covered)
            }
        }
    }
}

impl Rule {
    fn matches(&self, path: &str) -> bool {
        let options = MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        let mut suffix = path;
        loop {
            if self.patterns.iter().any(|pattern| pattern.matches_with(suffix, options))
                || self.match_directories
                    && suffix.match_indices(DIRECTORY_SEPARATOR).any(|(index, _)| {
                        self.patterns
                            .iter()
                            .any(|pattern| pattern.matches_with(&suffix[..index], options))
                    })
            {
                return true;
            }
            if self.anchored {
                return false;
            }
            let Some((_, remainder)) = suffix.split_once(DIRECTORY_SEPARATOR) else {
                return false;
            };
            suffix = remainder;
        }
    }
}

fn read_source(repository_path: &str, provider_kind: ProviderKind) -> Result<SourceRead> {
    for &path in codeowners_paths(provider_kind) {
        match git_engine::read_working_file(repository_path, path) {
            Ok(WorkingFileRead::Editable { content, .. }) => {
                return Ok(SourceRead::Found(Source { path: path.to_owned(), content }));
            }
            Ok(WorkingFileRead::Unavailable {
                reason: shared_types::WorkingFileUnavailable::Missing,
                ..
            }) => {}
            Ok(WorkingFileRead::Unavailable { .. }) => {
                return Ok(SourceRead::Unavailable(UNAVAILABLE_CODEOWNERS));
            }
            Err(error) if error.is_repository_unavailable() => {
                return Ok(SourceRead::RepositoryUnavailable);
            }
            Err(Error::WorkingFile { .. } | Error::WorkingFileUnsupported { .. }) => {
                return Ok(SourceRead::Unavailable(UNAVAILABLE_CODEOWNERS));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(SourceRead::Missing)
}

fn cache_key(
    repository_path: &str,
    since: i64,
    syntax: CodeownersSyntax,
    source: Option<&Source>,
    files: &[FileHotspot],
) -> Result<Vec<u8>> {
    let mut digest = Sha256::new();
    digest.update(repository_path.as_bytes());
    digest.update(since.to_be_bytes());
    digest.update([match syntax {
        CodeownersSyntax::GitHub => GITHUB_CACHE_KIND,
        CodeownersSyntax::GitLab => GITLAB_CACHE_KIND,
    }]);
    if let Some(source) = source {
        digest.update(source.path.as_bytes());
        digest.update(source.content.as_bytes());
    }
    digest.update(serde_json::to_vec(files).map_err(|_| invalid(OWNER_GAP_CACHE_KEY_INVALID))?);
    let mut key = vec![CACHE_KEY_VERSION];
    key.extend_from_slice(&digest.finalize());
    Ok(key)
}

fn compute(
    since: i64,
    syntax: CodeownersSyntax,
    source: Option<&Source>,
    files: &[FileHotspot],
) -> Result<OwnershipGaps> {
    let codeowners = match source {
        Some(source) => Some(Codeowners::parse(&source.content, syntax)?),
        None => None,
    };
    let mut directories = BTreeMap::<String, u32>::new();
    let mut uncovered = Vec::new();
    for file in files.iter().filter(|file| file.hotspot) {
        if file
            .path
            .split(DIRECTORY_SEPARATOR)
            .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(invalid(INVALID_HOTSPOT_PATH));
        }
        if codeowners.as_ref().is_some_and(|rules| rules.covers(&file.path)) {
            continue;
        }
        for (index, _) in file.path.match_indices(DIRECTORY_SEPARATOR) {
            let directory = file.path[..=index].to_owned();
            let count = directories.entry(directory).or_default();
            *count = count.checked_add(1).ok_or_else(|| invalid(OWNER_GAP_COUNT_OVERFLOW))?;
        }
        uncovered.push(OwnershipGapFile {
            path: file.path.clone(),
            commit_count: file.commit_count,
            insertions: file.insertions,
            deletions: file.deletions,
        });
    }
    let directories = directories
        .into_iter()
        .map(|(path, uncovered_hotspot_files)| OwnershipGapDirectory {
            path,
            uncovered_hotspot_files,
        })
        .collect();
    Ok(OwnershipGaps::Available {
        since,
        codeowners_path: source.map(|source| source.path.clone()),
        files: uncovered,
        directories,
    })
}

pub fn from_hotspots(
    database: &store::StoreHandle,
    repository_path: &str,
    provider_kind: Option<ProviderKind>,
    hotspots: FileHotspots,
) -> Result<OwnershipGaps> {
    let (since, files) = match hotspots {
        FileHotspots::Available { since, files } => (since, files),
        FileHotspots::IndexBuilding => return Ok(OwnershipGaps::IndexBuilding),
        FileHotspots::SnapshotReplaced => return Ok(OwnershipGaps::SnapshotReplaced),
        FileHotspots::Unavailable { reason } => {
            return match git_engine::repository_metadata(repository_path) {
                Ok(_) => Ok(OwnershipGaps::Unavailable { reason: Limited(reason) }),
                Err(error) if error.is_repository_unavailable() => {
                    Ok(OwnershipGaps::RepositoryUnavailable {
                        reason: UNAVAILABLE_REPOSITORY.to_owned(),
                    })
                }
                Err(error) => Err(error),
            };
        }
    };
    let Some(provider_kind) = provider_kind else {
        return Ok(OwnershipGaps::Unavailable { reason: SyntaxUnknown });
    };
    let syntax = match provider_kind {
        ProviderKind::GitHub => CodeownersSyntax::GitHub,
        ProviderKind::GitLab => CodeownersSyntax::GitLab,
        ProviderKind::Forgejo => {
            return Ok(OwnershipGaps::Unavailable { reason: SyntaxUnknown });
        }
    };
    let source = match read_source(repository_path, provider_kind)? {
        SourceRead::Found(source) => Some(source),
        SourceRead::Missing => None,
        SourceRead::RepositoryUnavailable => {
            return Ok(OwnershipGaps::RepositoryUnavailable {
                reason: UNAVAILABLE_REPOSITORY.to_owned(),
            });
        }
        SourceRead::Unavailable(reason) => {
            return Ok(OwnershipGaps::Unavailable { reason: Limited(reason.to_owned()) });
        }
    };
    let key = cache_key(repository_path, since, syntax, source.as_ref(), &files)?;
    if let Some(cached) = store::get_ownership_gaps(database, &key)? {
        return Ok(cached);
    }
    let result = match compute(since, syntax, source.as_ref(), &files) {
        Ok(result) => result,
        Err(Error::Validation { reason }) => {
            return Ok(OwnershipGaps::Unavailable { reason: Limited(reason) });
        }
        Err(error) => return Err(error),
    };
    store::put_ownership_gaps(database, repository_path, &key, &result)?;
    Ok(result)
}
