use serde::{Deserialize, Serialize};
use specta::Type;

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
    NoRemote,
    UnrecognizedRemotes,
    UnconnectedHost,
    Ambiguous { candidates: Vec<LinkedProviderRepository> },
    Resolved { repository: LinkedProviderRepository },
    AlreadyLinkedElsewhere { repository: LinkedProviderRepository },
    ProviderRepositoryAlreadyLinked { repository: LinkedProviderRepository },
    // see NGG-347: single candidate with no cached provider-repository row to
    // confirm it; refuses to resolve rather than trust an unverified folding.
    Unverified { repository: LinkedProviderRepository },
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
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReverseRepositoryLinkResolution {
    UnconnectedHost {
        host: String,
    },
    Ambiguous {
        candidates: Vec<LinkedProviderRepository>,
    },
    Resolved {
        #[serde(rename = "repoPath")]
        repo_path: String,
    },
    NotLocal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewTabRepositoryResolution {
    pub local_repository_id: String,
    pub repo_path: String,
}
