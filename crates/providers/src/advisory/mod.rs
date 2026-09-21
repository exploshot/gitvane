mod archive;
mod download;
mod record;

pub use archive::{
    inspect_archive, AdvisoryPackages, ArchiveInspection, MAX_ADVISORY_ARCHIVE_ENTRIES,
    MAX_ADVISORY_COMPRESSION_RATIO, MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES,
};
pub use download::{
    download_bundle, AdvisoryDownload, AdvisoryResponse, AdvisoryTransport, BundleBody,
    BundleFuture, BundleRequest, ReqwestAdvisoryTransport, StagedAdvisoryBundle,
    ADVISORY_BUNDLE_DEADLINE_SECONDS, OSV_BULK_ORIGIN_ALLOWLIST,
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
