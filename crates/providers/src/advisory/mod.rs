mod archive;
mod changes;
mod download;
mod record;

pub use archive::{
    AdvisoryPackages, ArchiveInspection, MAX_ADVISORY_ARCHIVE_ENTRIES,
    MAX_ADVISORY_CENTRAL_DIRECTORY_BYTES, MAX_ADVISORY_COMPRESSION_RATIO,
    MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES, inspect_archive,
};
pub use changes::{ChangeRequest, download_changes};
pub use download::{
    ADVISORY_BUNDLE_DEADLINE_SECONDS, AdvisoryDownload, AdvisoryResponse, AdvisoryTransport,
    BundleBody, BundleFuture, BundleRequest, FirstRequestAnnouncer, OSV_BULK_ORIGIN_ALLOWLIST,
    ReqwestAdvisoryTransport, StagedAdvisoryBundle, download_bundle,
};
pub use record::{MAX_ADVISORY_JSON_DEPTH, MAX_ADVISORY_JSON_NODES};

use shared_errors::{DependencyInsightsRejection, Error};

fn rejected(reason: DependencyInsightsRejection) -> Error {
    Error::DependencyInsights { reason }
}

fn invalid(identifier: &str, detail: impl ToString) -> Error {
    rejected(DependencyInsightsRejection::AdvisoryRecordInvalid {
        identifier: identifier.to_owned(),
        detail: detail.to_string(),
    })
}
