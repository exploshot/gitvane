mod credential;
mod host;
mod ids;
mod labels;
mod oid;
pub(crate) mod outbox_label;
mod paths;

pub use credential::{
    CREDENTIAL_REFERENCE_MAX_BYTES, CREDENTIAL_REFERENCE_MIN_HANDLE_BYTES,
    CREDENTIAL_REFERENCE_SCHEME, CredentialReference,
};
pub use host::{MAX_PROVIDER_HOST_BYTES, ProviderHost};
pub use ids::{RECORD_ID_BYTES, RECORD_ID_LENGTH, RecordId};
pub use labels::{
    AnchorState, DiffSide, MAX_PULL_REQUEST_SYNC_FAILURE_CODE_BYTES,
    MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES, PullRequestInboxBucket, PullRequestInboxStatus,
    PullRequestProviderFailure, PullRequestReviewDecision, PullRequestReviewerKind,
    PullRequestReviewerState, PullRequestState, PullRequestSyncFailure, PullRequestSyncStatus,
    ReviewDraftVerdict, StoredDeployment, StoredForeignStackTool, StoredProviderKind,
    StoredProviderRequestState, StoredStackOperationKind, StoredStackOperationStateTag,
    StoredStackProvenanceTag, StoredStackResolutionProvenance, StoredStackResolutionTier,
    StoredStackStepState, WorktreePresence,
};
pub use oid::{CommitOid, LONG_OID_LENGTH, SHORT_OID_LENGTH};
pub use paths::{LocalDirectoryPath, MAX_PATH_BYTES, RepoRelativePath};
pub use shared_types::outbox::{OutboxConflictReason, OutboxState};

macro_rules! sql_text_column {
    ($name:ident) => {
        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

macro_rules! text_column {
    ($name:ident) => {
        $crate::sql::types::sql_text_column!($name);

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(
                &self,
                serializer: S,
            ) -> core::result::Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> core::result::Result<Self, D::Error> {
                let raw = <String as serde::Deserialize>::deserialize(deserializer)?;
                Self::parse(&raw).map_err(serde::de::Error::custom)
            }
        }
    };
}

macro_rules! text_newtype {
    ($name:ident) => {
        $crate::sql::types::text_column!($name);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

macro_rules! column_labels {
    ($vis:vis $label:ident($value:ty), $parse:ident -> $name:ident, |$raw:ident| $invalid:expr,
     { $($variant:ident => $text:literal),+ $(,)? }) => {
        $vis fn $label(value: $value) -> &'static str {
            match value { $($name::$variant => $text),+ }
        }

        $vis fn $parse($raw: &str) -> Result<$name> {
            match $raw { $($text => Ok($name::$variant),)+ _ => Err($invalid) }
        }
    };
}

pub(crate) use {column_labels, sql_text_column, text_column, text_newtype};
