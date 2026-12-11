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
    ReviewCommentReply,
    ReviewThreadResolve,
    ReviewCommentReaction,
    ReviewCommentEdit,
    ReviewCommentDelete,
    ReviewCommentMinimize,
    ReviewThreadCreate,
    IssueCommentCreate,
    ReviewPendingCreate,
    ReviewPendingSubmit,
    ReviewDismiss,
}

pub const GITHUB_REVIEW_COMMENT_CAPABILITIES: [Capability; 11] = [
    Capability::ReviewCommentReply,
    Capability::ReviewThreadResolve,
    Capability::ReviewCommentReaction,
    Capability::ReviewCommentEdit,
    Capability::ReviewCommentDelete,
    Capability::ReviewCommentMinimize,
    Capability::ReviewThreadCreate,
    Capability::IssueCommentCreate,
    Capability::ReviewPendingCreate,
    Capability::ReviewPendingSubmit,
    Capability::ReviewDismiss,
];

enum Mapping {
    Wire(shared_types::provider::ProviderCapability),
    ReviewComment(&'static str),
}

impl Capability {
    pub fn label(self) -> &'static str {
        match self.mapping() {
            Mapping::Wire(capability) => capability.label(),
            Mapping::ReviewComment(label) => label,
        }
    }

    pub fn provider_capability(self) -> Option<shared_types::provider::ProviderCapability> {
        match self.mapping() {
            Mapping::Wire(capability) => Some(capability),
            Mapping::ReviewComment(_) => None,
        }
    }

    fn mapping(self) -> Mapping {
        use Mapping::{ReviewComment, Wire};
        use shared_types::provider::ProviderCapability as W;
        match self {
            Self::RepositoryDiscovery => Wire(W::RepositoryDiscovery),
            Self::ChangeRequestList => Wire(W::ChangeRequestList),
            Self::ChangeRequestSync => Wire(W::ChangeRequestSync),
            Self::ChangeRequestDetail => Wire(W::ChangeRequestDetail),
            Self::ChangeRequestDiff => Wire(W::ChangeRequestDiff),
            Self::ForkRelationship => Wire(W::ForkRelationship),
            Self::DraftChangeRequest => Wire(W::DraftChangeRequest),
            Self::ReviewThreads => Wire(W::ReviewThreads),
            Self::ReviewSummaries => Wire(W::ReviewSummaries),
            Self::ReviewSubmission => Wire(W::ReviewSubmission),
            Self::InlineComment => Wire(W::InlineComment),
            Self::Approvals => Wire(W::Approvals),
            Self::CheckRuns => Wire(W::CheckRuns),
            Self::CommitStatuses => Wire(W::CommitStatuses),
            Self::Pipelines => Wire(W::Pipelines),
            Self::ServerVersionReport => Wire(W::ServerVersionReport),
            Self::JobLogs => Wire(W::JobLogs),
            Self::TeamMembership => Wire(W::TeamMembership),
            Self::NativeStacks => Wire(W::NativeStacks),
            Self::ReviewCommentReply => ReviewComment("review comment reply"),
            Self::ReviewThreadResolve => ReviewComment("review thread resolution"),
            Self::ReviewCommentReaction => ReviewComment("review comment reaction"),
            Self::ReviewCommentEdit => ReviewComment("review comment edit"),
            Self::ReviewCommentDelete => ReviewComment("review comment deletion"),
            Self::ReviewCommentMinimize => ReviewComment("review comment minimization"),
            Self::ReviewThreadCreate => ReviewComment("review thread creation"),
            Self::IssueCommentCreate => ReviewComment("conversation comment creation"),
            Self::ReviewPendingCreate => ReviewComment("pending review creation"),
            Self::ReviewPendingSubmit => ReviewComment("pending review submission"),
            Self::ReviewDismiss => ReviewComment("review dismissal"),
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
