mod credential;
mod host;
mod ids;
mod labels;
mod oid;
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
    ReviewDraftState, ReviewDraftVerdict, StoredDeployment, StoredForeignStackTool,
    StoredProviderKind, StoredProviderRequestState, StoredStackOperationKind,
    StoredStackOperationStateTag, StoredStackProvenanceTag, StoredStackResolutionProvenance,
    StoredStackResolutionTier, StoredStackStepState, WorktreePresence,
};
pub use oid::{CommitOid, LONG_OID_LENGTH, SHORT_OID_LENGTH};
pub use paths::{LocalDirectoryPath, MAX_PATH_BYTES, RepoRelativePath};

macro_rules! sql_text_column {
    ($name:ident) => {
        impl diesel::serialize::ToSql<diesel::sql_types::Text, diesel::sqlite::Sqlite> for $name {
            fn to_sql<'b>(
                &'b self,
                out: &mut diesel::serialize::Output<'b, '_, diesel::sqlite::Sqlite>,
            ) -> diesel::serialize::Result {
                out.set_value(self.as_str().to_string());
                Ok(diesel::serialize::IsNull::No)
            }
        }

        impl diesel::deserialize::FromSql<diesel::sql_types::Text, diesel::sqlite::Sqlite>
            for $name
        {
            fn from_sql(
                value: <diesel::sqlite::Sqlite as diesel::backend::Backend>::RawValue<'_>,
            ) -> diesel::deserialize::Result<Self> {
                let raw = <String as diesel::deserialize::FromSql<
                    diesel::sql_types::Text,
                    diesel::sqlite::Sqlite,
                >>::from_sql(value)?;
                Self::parse(&raw).map_err(|error| -> Box<dyn std::error::Error + Send + Sync> {
                    Box::new(error)
                })
            }
        }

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

pub(crate) use {sql_text_column, text_column};
