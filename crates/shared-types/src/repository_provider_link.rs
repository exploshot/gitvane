use serde::{Deserialize, Serialize};
use specta::Type;

use crate::WorkspaceReview;
use crate::provider::ProviderRepository;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkedProviderRepository {
    pub provider_account_id: String,
    pub host: String,
    pub full_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnrecognizedRemote {
    pub sanitized_url: String,
    pub reason: String,
}

// see NGG-344: no Option/fallback outcomes; each variant is a distinct,
// caller-visible resolution so a miss never silently picks an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ForwardRepositoryLinkResolution {
    Unavailable,
    Superseded {
        #[serde(rename = "fullPath")]
        full_path: String,
        #[serde(rename = "replacementRemoteId")]
        replacement_remote_id: Option<String>,
    },
    NoRemote,
    UnrecognizedRemotes,
    UnconnectedHost,
    Ambiguous {
        candidates: Vec<LinkedProviderRepository>,
    },
    Resolved {
        repository: LinkedProviderRepository,
    },
    AlreadyLinkedElsewhere {
        repository: LinkedProviderRepository,
    },
    ProviderRepositoryAlreadyLinked {
        repository: LinkedProviderRepository,
    },
    // see NGG-347: single candidate with no cached provider-repository row to
    // confirm it; refuses to resolve rather than trust an unverified folding.
    Unverified {
        repository: LinkedProviderRepository,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(rename = "linkedRemoteId")]
        #[specta(optional)]
        linked_remote_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StaleRemoteUrl {
    pub remote_full_path: String,
    pub current_full_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MappedProviderRepository {
    pub repository: ProviderRepository,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub stale_remote_url: Option<StaleRemoteUrl>,
}

// see NGG-344: the failures travel with every resolution, success included, so
// an unreadable remote or an unconnected host is never dropped or recounted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForwardRepositoryLinkOutcome {
    pub resolution: ForwardRepositoryLinkResolution,
    pub unrecognized_remotes: Vec<UnrecognizedRemote>,
    pub unconnected_hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReverseRepositoryLinkResolution {
    UnconnectedHost {
        host: String,
    },
    Ambiguous {
        candidates: Vec<LinkedProviderRepository>,
    },
    Resolved {
        #[serde(rename = "localRepositoryId")]
        local_repository_id: String,
    },
    NotLocal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewTabRepositoryResolution {
    pub local_repository_id: String,
    pub repo_path: String,
    pub grant_recovery_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolveRemoteBranchReviewRequest {
    pub repo_path: String,
    pub remote_ref_name: String,
    pub expected_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteBranchReviewUnavailableReason {
    InvalidRemoteReference,
    MissingSelectedRemote,
    StaleExpectedOid,
    UnrecognizedSelectedRemote,
    DisconnectedAccount,
    ProviderRepositoryNotCached,
    RepositoryNotLinked,
    AmbiguousProviderRepository,
    NoMatchingOpenPullRequest,
    AmbiguousMatchingPullRequests,
    ForkPullRequest,
    InvalidInventoryCursor,
    RepeatedInventoryCursor,
    InventoryTruncated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ResolveRemoteBranchReviewResolution {
    Resolved { review: WorkspaceReview },
    Unavailable { reason: RemoteBranchReviewUnavailableReason },
}
