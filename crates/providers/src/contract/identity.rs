use std::fmt;

use shared_errors::{Error, Result};

use crate::transport::origin::InstanceOrigin;

pub const MAX_ACCOUNT_BYTES: usize = 255;
pub const MAX_NAMESPACE_SEGMENTS: usize = 20;
pub const MAX_LOCATOR_SEGMENT_BYTES: usize = 255;

const PATH_SEPARATOR: char = '/';
const PARENT_SEGMENT: &str = "..";
const CURRENT_SEGMENT: &str = ".";
const GITHUB_LABEL: &str = "github";
const GITLAB_LABEL: &str = "gitlab";
const INVALID_ACCOUNT: &str = "provider account name is invalid";
const INVALID_LOCATOR: &str = "provider repository path is invalid";
const INVALID_REMOTE_ID: &str = "provider repository identifier is invalid";
const MINIMUM_LOCATOR_DEPTH: usize = 2;
const FLAT_NAMESPACE_DEPTH: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProviderKind {
    GitHub,
    GitLab,
}

impl ProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => GITHUB_LABEL,
            Self::GitLab => GITLAB_LABEL,
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Deployment {
    Cloud,
    SelfHosted,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AccountId(String);

impl AccountId {
    pub fn new(raw: &str) -> Result<Self> {
        let acceptable = !raw.is_empty()
            && raw.len() <= MAX_ACCOUNT_BYTES
            && !raw.chars().any(|character| {
                character.is_control() || character.is_whitespace() || character == PATH_SEPARATOR
            });
        if !acceptable {
            return Err(Error::Validation { reason: INVALID_ACCOUNT.to_owned() });
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderInstance {
    kind: ProviderKind,
    deployment: Deployment,
    api_origin: InstanceOrigin,
    web_origin: InstanceOrigin,
}

impl ProviderInstance {
    pub fn new(
        kind: ProviderKind,
        deployment: Deployment,
        api_origin: InstanceOrigin,
        web_origin: InstanceOrigin,
    ) -> Self {
        Self { kind, deployment, api_origin, web_origin }
    }

    pub fn kind(&self) -> ProviderKind {
        self.kind
    }

    pub fn deployment(&self) -> Deployment {
        self.deployment
    }

    pub fn origin(&self) -> &InstanceOrigin {
        &self.api_origin
    }

    pub fn web_origin(&self) -> &InstanceOrigin {
        &self.web_origin
    }

    pub fn id(&self) -> String {
        format!("{}|{}", self.kind.label(), self.api_origin.canonical())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AccountScope {
    instance: ProviderInstance,
    account: AccountId,
}

impl AccountScope {
    pub fn new(instance: ProviderInstance, account: AccountId) -> Self {
        Self { instance, account }
    }

    pub fn instance(&self) -> &ProviderInstance {
        &self.instance
    }

    pub fn account(&self) -> &AccountId {
        &self.account
    }

    pub fn id(&self) -> String {
        format!("{}|{}", self.instance.id(), self.account.as_str())
    }

    pub fn isolates(&self, other: &Self) -> bool {
        self.instance != other.instance || self.account != other.account
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepositoryLocator {
    namespace: Vec<String>,
    name: String,
}

impl RepositoryLocator {
    pub fn parse(raw: &str) -> Result<Self> {
        let malformed = || Error::Validation { reason: INVALID_LOCATOR.to_owned() };
        let segments: Vec<&str> = raw.split(PATH_SEPARATOR).collect();
        let acceptable = segments.len() >= MINIMUM_LOCATOR_DEPTH
            && segments.len() <= MAX_NAMESPACE_SEGMENTS
            && segments.iter().all(|segment| {
                !segment.is_empty()
                    && segment.len() <= MAX_LOCATOR_SEGMENT_BYTES
                    && *segment != PARENT_SEGMENT
                    && *segment != CURRENT_SEGMENT
                    && !segment.chars().any(|character| {
                        character.is_control() || character.is_whitespace() || character == '%'
                    })
            });
        if !acceptable {
            return Err(malformed());
        }
        let (name, namespace) = segments.split_last().ok_or_else(malformed)?;
        Ok(Self {
            namespace: namespace.iter().map(|segment| (*segment).to_owned()).collect(),
            name: (*name).to_owned(),
        })
    }

    pub fn namespace(&self) -> &[String] {
        &self.namespace
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn owner(&self) -> Option<&str> {
        self.namespace.first().map(String::as_str)
    }

    pub fn is_nested(&self) -> bool {
        self.namespace.len() > 1
    }

    pub fn full_path(&self) -> String {
        let mut segments = self.namespace.clone();
        segments.push(self.name.clone());
        segments.join("/")
    }

    pub fn require_flat(&self) -> Result<(&str, &str)> {
        if self.namespace.len() != FLAT_NAMESPACE_DEPTH {
            return Err(Error::Validation { reason: INVALID_LOCATOR.to_owned() });
        }
        let owner =
            self.owner().ok_or_else(|| Error::Validation { reason: INVALID_LOCATOR.to_owned() })?;
        Ok((owner, &self.name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteRepositoryId(String);

impl RemoteRepositoryId {
    pub fn new(raw: &str) -> Result<Self> {
        let acceptable = !raw.is_empty()
            && raw.len() <= MAX_ACCOUNT_BYTES
            && raw.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte == b'='
            });
        if !acceptable {
            return Err(Error::Validation { reason: INVALID_REMOTE_ID.to_owned() });
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn from_number(value: u64) -> Self {
        Self(value.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepositoryIdentity {
    scope: AccountScope,
    remote_id: RemoteRepositoryId,
    locator: RepositoryLocator,
}

impl RepositoryIdentity {
    pub fn new(
        scope: AccountScope,
        remote_id: RemoteRepositoryId,
        locator: RepositoryLocator,
    ) -> Self {
        Self { scope, remote_id, locator }
    }

    pub fn scope(&self) -> &AccountScope {
        &self.scope
    }

    pub fn remote_id(&self) -> &RemoteRepositoryId {
        &self.remote_id
    }

    pub fn locator(&self) -> &RepositoryLocator {
        &self.locator
    }

    pub fn is_same_repository(&self, other: &Self) -> bool {
        self.scope == other.scope && self.remote_id == other.remote_id
    }

    pub fn renamed_to(&self, locator: RepositoryLocator) -> Self {
        Self { scope: self.scope.clone(), remote_id: self.remote_id.clone(), locator }
    }
}
