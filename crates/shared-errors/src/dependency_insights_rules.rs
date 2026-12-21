#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DependencyInsightsRejection {
    #[error("dependency inventory has no matched status for {package}")]
    InventoryIdentityMissing { package: String },
    #[error("dependency inventory status is inconsistent for {package}")]
    InventoryStatusInvalid { package: String },
    #[error("advisory bundle of {bytes} bytes exceeds the corpus budget of {limit} bytes")]
    BundleOverBudget { bytes: u64, limit: u64 },
    #[error("advisory bundle origin '{origin}' is not an allowed bulk export origin")]
    BundleOriginRejected { origin: String },
    #[error("advisory bundle digest {observed} does not match the expected {expected}")]
    BundleDigestMismatch { expected: String, observed: String },
    #[error("advisory archive entry '{entry}' is not a bounded archive-relative path")]
    ArchiveEntryPathRejected { entry: String },
    #[error("advisory archive entry '{entry}' of {bytes} bytes exceeds the cap of {limit} bytes")]
    ArchiveEntryOverCap { entry: String, bytes: u64, limit: u64 },
    #[error("advisory record '{identifier}' is invalid: {detail}")]
    AdvisoryRecordInvalid { identifier: String, detail: String },
    #[error("manifest '{manifest}' could not be parsed: {detail}")]
    ManifestParseFailed { manifest: String, detail: String },
    #[error("lockfile '{lockfile}' could not be parsed: {detail}")]
    LockfileParseFailed { lockfile: String, detail: String },
    #[error("no workspace root resolves for manifest '{manifest}'")]
    WorkspaceRootNotResolvable { manifest: String },
    #[error("online dependency scanning is disabled")]
    OnlineScanDisabled,
    #[error("no advisory corpus is present")]
    CorpusAbsent,
    #[error("the advisory corpus is {age_hours}h old, beyond the {horizon_hours}h horizon")]
    CorpusStaleBeyondHorizon { age_hours: u64, horizon_hours: u64 },
    #[error("advisory corpus sync failed: {failures}")]
    CorpusSyncFailed { failures: String },
    #[error("a token is required for '{ecosystem}' but none is available")]
    TokenRequiredButAbsent { ecosystem: String },
    #[error("dependency analysis request '{request}' was superseded")]
    RequestSuperseded { request: String },
    #[error("no advisory bundle source is configured for '{advisory_source}'")]
    AdvisorySourceUnconfigured { advisory_source: String },
    #[error("ecosystem '{ecosystem}' is not enabled")]
    EcosystemDisabled { ecosystem: String },
    #[error("the enabled ecosystem list is not a subset of the canonical ecosystem sequence")]
    EnabledEcosystemsNotCanonical,
    #[error("advisory corpus budget {bytes} is outside {minimum}..={maximum} bytes")]
    CorpusBudgetOutOfRange { bytes: u64, minimum: u64, maximum: u64 },
    #[error("advisory sync cadence {hours}h is outside {minimum}..={maximum} hours")]
    SyncCadenceOutOfRange { hours: u32, minimum: u32, maximum: u32 },
    #[error("dependency insight schema version {version} is unsupported")]
    UnsupportedSchemaVersion { version: u32 },
    #[error("a package name from source '{package_source}' may never leave this machine")]
    PrivateSourceNotTransmittable { package_source: String },
    #[error("a dependency name of {length} bytes exceeds the {limit} byte cap")]
    DependencyNameTooLong { length: usize, limit: usize },
    #[error("release package name is invalid for {ecosystem}")]
    ReleasePackageNameInvalid { ecosystem: String },
    #[error("release origin {origin} is not allowed")]
    ReleaseOriginRejected { origin: String },
    #[error("release response of {bytes} bytes exceeds {limit}")]
    ReleaseResponseOverCap { bytes: u64, limit: u64 },
    #[error("invalid {ecosystem} release payload: {detail}")]
    ReleasePayloadInvalid { ecosystem: String, detail: String },
    #[error("{ecosystem} release request failed: {detail}")]
    ReleaseRequestFailed { ecosystem: String, detail: String },
    #[error("{ecosystem} release HTTP status {status} rejected")]
    ReleaseHttpStatusRejected { ecosystem: String, status: u16 },
    #[error("{ecosystem} release request rate limited")]
    ReleaseRateLimited { ecosystem: String, retry_after_seconds: Option<u64> },
    #[error("version bump of {package} from {current} to {target} is not newer")]
    BumpTargetNotNewer { package: String, current: String, target: String },
    #[error("lockfile {lockfile} cannot be rewritten for {package}: {reason}")]
    LockfileNeedsResolver { lockfile: String, package: String, reason: String },
    #[error("lockfile format of {lockfile} is not supported")]
    LockfileFormatUnsupported { lockfile: String },
    #[error("bump path {path} is not an allowed manifest or lockfile")]
    BumpPathNotAllowed { path: String },
    #[error("usage scan matched more lines than the cap of {limit}")]
    UsageScanOverCap { limit: u64 },
    #[error("cooldown of {days} days exceeds the maximum of {maximum}")]
    CooldownOutOfRange { days: u32, maximum: u32 },
    #[error("licence expression of {package} is invalid")]
    LicenseExpressionInvalid { package: String },
    #[error("dependency usage query invalid: {detail}")]
    UsageQueryInvalid { detail: String },
    #[error("dependency bump plan invalid: {detail}")]
    BumpPlanInvalid { detail: String },
    #[error("manifest {manifest} is not in the dependency inventory")]
    ManifestNotInInventory { manifest: String },
    #[error("release data for {package} is not cached; run the online scan first")]
    ReleaseDataUnavailable { package: String },
}
