use crate::provider::ProviderKind;
use crate::remote_clone::CloneUrl;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, RemoteCloneRefusal, Result};

pub const FIRST_FORGE_PAGE: u32 = 1;
const MAX_QUERY_BYTES: usize = 256;
const MAX_OWNER_BYTES: usize = 255;
const GIT_SUFFIX: &str = ".git";
const PATH_SEPARATOR: char = '/';
const USERINFO_SEPARATOR: char = '@';
const OWNER_SEPARATOR: &str = "/";
const CURRENT_SEGMENT: &str = ".";
const PARENT_SEGMENT: &str = "..";
const SCP_SEPARATOR: char = ':';
const QUALIFIER_SEPARATOR: char = ':';
const OWNER_EXTRA_CHARS: [char; 3] = ['.', '_', '-'];
const SCHEME_SEPARATOR: &str = "://";
const GITHUB_HOST: &str = "github.com";
const GITLAB_HOST: &str = "gitlab.com";
pub const CODEBERG_HOST: &str = "codeberg.org";
const OWNER_REPOSITORY_SEGMENTS: usize = 2;
const MIN_PATH_SEGMENTS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeKind {
    GitHub,
    GitLab,
    Forgejo,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredForgeHost {
    pub host: String,
    pub kind: ProviderKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCloneTarget {
    pub kind: ForgeKind,
    pub host: String,
    pub owner_path: String,
    pub repository_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeVisibility {
    Public,
    Private,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepository {
    pub full_path: String,
    pub name: String,
    pub web_url: String,
    pub clone_url: String,
    pub visibility: ForgeVisibility,
    pub stars: u64,
    pub pushed_at: Option<String>,
    pub is_fork: bool,
    pub cloned_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepositoryPage {
    pub items: Vec<ForgeRepository>,
    pub page: u32,
    pub has_more: bool,
    #[serde(default)]
    pub unavailable_local_repositories: Vec<LocalRepositoryUnavailable>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalRepositoryUnavailable {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRepositoryQuery {
    search: Option<String>,
    owner: Option<String>,
    page: u32,
}

impl ForgeRepositoryQuery {
    pub fn new(search: Option<String>, owner: Option<String>, page: u32) -> Result<Self> {
        if page < FIRST_FORGE_PAGE {
            return Err(invalid_query());
        }
        let search = search.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
        if search.as_ref().is_some_and(|text| {
            text.len() > MAX_QUERY_BYTES
                || text.chars().any(|c| c.is_control() || c == QUALIFIER_SEPARATOR)
        }) {
            return Err(invalid_query());
        }
        let owner = owner.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
        if owner.as_ref().is_some_and(|text| !is_owner_path(text)) {
            return Err(invalid_query());
        }
        Ok(Self { search, owner, page })
    }

    pub fn search(&self) -> Option<&str> {
        self.search.as_deref()
    }

    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    pub fn page(&self) -> u32 {
        self.page
    }
}

fn invalid_query() -> Error {
    Error::Validation { reason: "forge repository query is invalid".to_owned() }
}

fn invalid_url() -> Error {
    Error::RemoteClone { reason: RemoteCloneRefusal::InvalidUrl }
}

fn is_owner_path(text: &str) -> bool {
    text.len() <= MAX_OWNER_BYTES
        && !text.starts_with(PATH_SEPARATOR)
        && !text.ends_with(PATH_SEPARATOR)
        && text.split(PATH_SEPARATOR).all(|segment| {
            !segment.is_empty()
                && segment != CURRENT_SEGMENT
                && segment != PARENT_SEGMENT
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || OWNER_EXTRA_CHARS.contains(&c))
        })
}

fn remote_path(url: &CloneUrl) -> Option<&str> {
    let text = url.as_str();
    match text.split_once(SCHEME_SEPARATOR) {
        Some((_, rest)) => rest.find(PATH_SEPARATOR).map(|index| &rest[index..]),
        None => text.split_once(SCP_SEPARATOR).map(|(_, path)| path),
    }
}

pub fn detect_forge(
    url: &CloneUrl,
    configured: &[ConfiguredForgeHost],
) -> Result<ForgeCloneTarget> {
    if url.host().is_empty() {
        return Err(invalid_url());
    }
    let host = url.host().to_ascii_lowercase();
    let path = remote_path(url).ok_or_else(invalid_url)?.trim_matches(PATH_SEPARATOR);
    let path = path.trim_end_matches(GIT_SUFFIX).trim_end_matches(PATH_SEPARATOR);
    let segments: Vec<&str> = path.split(PATH_SEPARATOR).collect();
    if segments.len() < MIN_PATH_SEGMENTS || segments.iter().any(|segment| segment.is_empty()) {
        return Err(invalid_url());
    }
    let kind = forge_kind(&host, configured);
    if matches!(kind, ForgeKind::GitHub | ForgeKind::Forgejo)
        && segments.len() != OWNER_REPOSITORY_SEGMENTS
    {
        return Err(invalid_url());
    }
    let (repository_name, owner) = segments.split_last().ok_or_else(invalid_url)?;
    Ok(ForgeCloneTarget {
        kind,
        host,
        owner_path: owner.join(OWNER_SEPARATOR),
        repository_name: (*repository_name).to_owned(),
    })
}

fn forge_kind(host: &str, configured: &[ConfiguredForgeHost]) -> ForgeKind {
    if let Some(entry) = configured.iter().find(|entry| entry.host.eq_ignore_ascii_case(host)) {
        return match entry.kind {
            ProviderKind::GitHub => ForgeKind::GitHub,
            ProviderKind::GitLab => ForgeKind::GitLab,
            ProviderKind::Forgejo => ForgeKind::Forgejo,
        };
    }
    match host {
        GITHUB_HOST => ForgeKind::GitHub,
        GITLAB_HOST => ForgeKind::GitLab,
        CODEBERG_HOST => ForgeKind::Forgejo,
        _ => ForgeKind::Unknown,
    }
}

pub fn sibling_repository_url(url: &str, path: &str, sibling: &str) -> Option<String> {
    let stem = url.trim_end_matches(PATH_SEPARATOR).trim_end_matches(GIT_SUFFIX);
    let start = stem.len().checked_sub(path.len())?;
    let (root, held) = stem.split_at_checked(start)?;
    held.eq_ignore_ascii_case(path).then(|| format!("{root}{sibling}"))
}

pub fn normalized_remote_identity(text: &str) -> Option<String> {
    let (authority, path) = match text.split_once(SCHEME_SEPARATOR) {
        Some((_, rest)) => rest.split_once(PATH_SEPARATOR)?,
        None => text.split_once(SCP_SEPARATOR)?,
    };
    let host_port = authority.rsplit(USERINFO_SEPARATOR).next()?;
    let host = host_port.split(SCP_SEPARATOR).next()?;
    let path = path.trim_matches(PATH_SEPARATOR).trim_end_matches(GIT_SUFFIX);
    (!host.is_empty() && !path.is_empty())
        .then(|| format!("{}/{}", host.to_ascii_lowercase(), path.to_ascii_lowercase()))
}
