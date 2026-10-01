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
        match self {
            Self::RepositoryDiscovery => "repository discovery",
            Self::ChangeRequestList => "pull or merge request listing",
            Self::ChangeRequestSync => "pull or merge request cloud sync page",
            Self::ChangeRequestDetail => "pull or merge request detail",
            Self::ChangeRequestDiff => "pull or merge request diff",
            Self::ForkRelationship => "fork relationship",
            Self::DraftChangeRequest => "draft pull or merge request",
            Self::ReviewThreads => "inline review threads",
            Self::ReviewSummaries => "review summaries",
            Self::ReviewSubmission => "review submission",
            Self::InlineComment => "inline comment",
            Self::Approvals => "approval rules",
            Self::CheckRuns => "check runs",
            Self::CommitStatuses => "commit statuses",
            Self::Pipelines => "pipelines",
            Self::ServerVersionReport => "server version report",
            Self::JobLogs => "job logs",
            Self::TeamMembership => "viewer team membership",
            // see NGG-377: GitHub native Stacks REST API (public preview).
            Self::NativeStacks => "native stacked pull request API",
        }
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

impl ServerVersion {
    pub fn release(&self) -> Option<&str> {
        match self {
            Self::SelfHosted { release } => Some(release),
            Self::Cloud | Self::Undisclosed => None,
        }
    }

    pub fn numeric(&self) -> Option<Vec<u32>> {
        let release = self.release()?;
        if release.is_empty() || release.len() > MAX_VERSION_BYTES {
            return None;
        }
        let core = match release.split_once('-') {
            Some((core, _)) => core,
            None => release,
        };
        if !core.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.') {
            return None;
        }
        core.split('.').map(|part| part.parse::<u32>().ok()).collect()
    }

    pub fn at_least(&self, minimum: &[u32]) -> bool {
        match self {
            Self::Cloud => true,
            Self::Undisclosed => false,
            Self::SelfHosted { .. } => match self.numeric() {
                Some(parts) => version_at_least(&parts, minimum),
                None => false,
            },
        }
    }
}

fn version_at_least(parts: &[u32], minimum: &[u32]) -> bool {
    let mut actual = parts.iter();
    let mut required = minimum.iter();
    loop {
        match (actual.next(), required.next()) {
            (_, None) => return true,
            (None, Some(component)) => {
                return *component == 0 && required.all(|remaining| *remaining == 0);
            }
            (Some(left), Some(right)) if left > right => return true,
            (Some(left), Some(right)) if left < right => return false,
            (Some(_), Some(_)) => continue,
        }
    }
}
