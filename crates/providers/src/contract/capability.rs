use std::collections::BTreeSet;

use shared_errors::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    RepositoryDiscovery,
    ChangeRequestList,
    ChangeRequestSync,
    ChangeRequestDetail,
    ChangeRequestDiff,
    ForkRelationship,
    DraftChangeRequest,
    ReviewThreads,
    ReviewSummaries,
    ReviewSubmission,
    InlineComment,
    Approvals,
    CheckRuns,
    CommitStatuses,
    Pipelines,
    ServerVersionReport,
    JobLogs,
    TeamMembership,
    NativeStacks,
}

impl Capability {
    pub fn label(self) -> &'static str {
        shared_types::provider::ProviderCapability::from(self).label()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilitySet(BTreeSet<Capability>);

impl CapabilitySet {
    pub fn from_supported(capabilities: &[Capability]) -> Self {
        Self(capabilities.iter().copied().collect())
    }

    pub fn supports(&self, capability: Capability) -> bool {
        self.0.contains(&capability)
    }

    pub fn supported(&self) -> impl Iterator<Item = Capability> + '_ {
        self.0.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn require(&self, capability: Capability) -> Result<()> {
        if self.supports(capability) {
            Ok(())
        } else {
            Err(Error::Provider {
                provider: capability.label().to_owned(),
                detail: UNSUPPORTED_CAPABILITY.to_owned(),
            })
        }
    }
}

pub const UNSUPPORTED_CAPABILITY: &str =
    "the configured provider deployment does not expose this capability";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapabilityOutcome<T> {
    Available(T),
    Unavailable { capability: Capability, detail: String },
}

impl<T> CapabilityOutcome<T> {
    pub fn unavailable(capability: Capability) -> Self {
        Self::Unavailable { capability, detail: UNSUPPORTED_CAPABILITY.to_owned() }
    }

    pub fn available(&self) -> Option<&T> {
        match self {
            Self::Available(value) => Some(value),
            Self::Unavailable { .. } => None,
        }
    }

    pub fn into_available(self) -> Result<T> {
        match self {
            Self::Available(value) => Ok(value),
            Self::Unavailable { capability, detail } => {
                Err(Error::Provider { provider: capability.label().to_owned(), detail })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerVersion {
    Cloud,
    SelfHosted { release: String },
    Undisclosed,
}

pub const MAX_VERSION_BYTES: usize = 64;
const VERSION_PROVIDER: &str = "server version";
const INVALID_VERSION_DETAIL: &str = "the server reported a malformed version";
const GITLAB_EDITION_SUFFIXES: [&str; 2] = ["ee", "ce"];

impl ServerVersion {
    pub fn release(&self) -> Option<&str> {
        match self {
            Self::SelfHosted { release } => Some(release),
            Self::Cloud | Self::Undisclosed => None,
        }
    }

    pub fn numeric(&self) -> Result<Option<semver::Version>> {
        let Some(release) = self.release() else {
            return Ok(None);
        };
        if release.is_empty() || release.len() > MAX_VERSION_BYTES {
            return Err(invalid_version());
        }
        let version = semver::Version::parse(release).map_err(|_| invalid_version())?;
        u32::try_from(version.major).map_err(|_| invalid_version())?;
        u32::try_from(version.minor).map_err(|_| invalid_version())?;
        u32::try_from(version.patch).map_err(|_| invalid_version())?;
        Ok(Some(version))
    }

    pub fn at_least(&self, minimum: &[u32]) -> Result<bool> {
        match self {
            Self::Cloud => Ok(true),
            Self::Undisclosed => Ok(false),
            Self::SelfHosted { .. } => self
                .numeric()?
                .map(|version| version_at_least(&version, minimum))
                .ok_or_else(invalid_version),
        }
    }
}

fn invalid_version() -> Error {
    Error::Provider {
        provider: VERSION_PROVIDER.to_owned(),
        detail: INVALID_VERSION_DETAIL.to_owned(),
    }
}

fn version_at_least(version: &semver::Version, minimum: &[u32]) -> bool {
    let parts = [version.major, version.minor, version.patch];
    let mut actual = parts.iter();
    let mut required = minimum.iter();
    loop {
        match (actual.next(), required.next()) {
            (_, None) => return is_stable_or_gitlab_edition(version),
            (None, Some(component)) => {
                return *component == 0
                    && required.all(|remaining| *remaining == 0)
                    && is_stable_or_gitlab_edition(version);
            }
            (Some(left), Some(right)) if *left > u64::from(*right) => return true,
            (Some(left), Some(right)) if *left < u64::from(*right) => return false,
            (Some(_), Some(_)) => continue,
        }
    }
}

fn is_stable_or_gitlab_edition(version: &semver::Version) -> bool {
    version.pre.is_empty() || GITLAB_EDITION_SUFFIXES.contains(&version.pre.as_str())
}

impl From<Capability> for shared_types::provider::ProviderCapability {
    fn from(capability: Capability) -> Self {
        match capability {
            Capability::RepositoryDiscovery => Self::RepositoryDiscovery,
            Capability::ChangeRequestList => Self::ChangeRequestList,
            Capability::ChangeRequestSync => Self::ChangeRequestSync,
            Capability::ChangeRequestDetail => Self::ChangeRequestDetail,
            Capability::ChangeRequestDiff => Self::ChangeRequestDiff,
            Capability::ForkRelationship => Self::ForkRelationship,
            Capability::DraftChangeRequest => Self::DraftChangeRequest,
            Capability::ReviewThreads => Self::ReviewThreads,
            Capability::ReviewSummaries => Self::ReviewSummaries,
            Capability::ReviewSubmission => Self::ReviewSubmission,
            Capability::InlineComment => Self::InlineComment,
            Capability::Approvals => Self::Approvals,
            Capability::CheckRuns => Self::CheckRuns,
            Capability::CommitStatuses => Self::CommitStatuses,
            Capability::Pipelines => Self::Pipelines,
            Capability::ServerVersionReport => Self::ServerVersionReport,
            Capability::JobLogs => Self::JobLogs,
            Capability::TeamMembership => Self::TeamMembership,
            Capability::NativeStacks => Self::NativeStacks,
        }
    }
}
