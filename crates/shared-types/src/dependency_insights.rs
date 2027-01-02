use shared_errors::{DependencyInsightsRejection, Error, Result};

use crate::package_versions::{
    PackageVersion, go_version, maven_version, nuget_version, plain_version, python_version,
};

pub const DEPENDENCY_INSIGHTS_SCHEMA_VERSION: u32 = 5;
pub const DEPENDENCY_RESOLVER_VERSION: u32 = 10;
pub const DEPENDENCY_ECOSYSTEM_COUNT: usize = 9;
pub const DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES: u64 = 1_073_741_824;
pub const MIN_ADVISORY_CORPUS_BYTES: u64 = 67_108_864;
pub const MAX_ADVISORY_CORPUS_BYTES: u64 = 8_589_934_592;
pub const MAX_ADVISORY_BUNDLE_BYTES: u64 = 2_147_483_648;
pub const MAX_ADVISORY_ARCHIVE_ENTRY_BYTES: u64 = 4_194_304;
pub const ADVISORY_FRESHNESS_HORIZON_HOURS: u32 = 168;
pub const DEFAULT_ADVISORY_SYNC_CADENCE_HOURS: u32 = 24;
pub const MIN_ADVISORY_SYNC_CADENCE_HOURS: u32 = 1;
pub const MAX_ADVISORY_SYNC_CADENCE_HOURS: u32 = 720;
pub const NPM_RELEASE_TIMES_CACHE_KEY: &str = "npm:release-times";
pub const INSTALLED_LICENSE_CACHE_KEY: &str = "installed-license";
pub const MAX_DEPENDENCY_INSIGHTS: usize = 20_000;
pub const MAX_DEPENDENCY_SELECTION_ID_BYTES: usize = 128;
pub const MAX_DEPENDENCY_REVISION_BYTES: usize = 256;
const FORBIDDEN_REVISION_CHARACTERS: [char; 8] = [' ', '~', '^', ':', '?', '*', '[', '\\'];
const INVALID_REVISION: &str = "invalid dependency revision";
const INVALID_SELECTION: &str = "invalid dependency selection identity or generation";
const INVALID_SELECTOR: &str = "invalid dependency lookup selector";
pub const MAX_DEPENDENCY_NAME_BYTES: usize = 512;
pub const MAX_DEPENDENCY_VERSION_BYTES: usize = 256;
pub const MAX_DEPENDENCY_PATH_BYTES: usize = 4_096;
pub const RELEASE_CACHE_MAX_AGE_SECONDS: u64 = 24 * 60 * 60;
pub const MAX_ADVISORY_ALIASES: usize = 64;
pub const MAX_ADVISORY_LINKS: usize = 32;
pub const MAX_ADVISORY_SUMMARY_BYTES: usize = 4_096;
pub const MAX_ADVISORY_FINDINGS: usize = 1_024;
pub const MAX_ADVISORY_REJECTED_PACKAGES: usize = 100_000;
pub const MAX_ADVISORY_AFFECTED_VERSIONS: usize = 4_096;
pub const ADVISORY_BUNDLE_DIGEST_HEX_LENGTH: usize = 64;
pub const DEPENDENCY_CLEAR_STATUS_COPY: &str = "No known vulnerabilities found";
pub const OSV_BULK_EXPORT_SOURCE_NAME: &str = "osvBulkExport";

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum Ecosystem {
    Npm,
    CratesIo,
    #[serde(rename = "nuget")]
    NuGet,
    #[serde(rename = "pypi")]
    PyPi,
    Go,
    Maven,
    Conan,
    Vcpkg,
    Other,
}

pub const NUGET_PROJECT_SUFFIXES: [&str; 3] = [".csproj", ".fsproj", ".vbproj"];
pub const NUGET_CENTRAL_FILE: &str = "Directory.Packages.props";
pub const PYTHON_PROJECT_FILE: &str = "pyproject.toml";
pub const PYTHON_REQUIREMENTS_PREFIX: &str = "requirements";
pub const PYTHON_REQUIREMENTS_SUFFIX: &str = ".txt";
pub const GO_MANIFEST: &str = "go.mod";
pub const GO_WORK_FILE: &str = "go.work";
pub const MAVEN_MANIFEST: &str = "pom.xml";
pub const MAVEN_SETTINGS: &str = "settings.xml";
pub const GRADLE_CATALOG: &str = "libs.versions.toml";
pub const GRADLE_LOCKS: [&str; 2] = ["gradle.lockfile", "buildscript-gradle.lockfile"];
pub const GRADLE_BUILDS: [&str; 2] = ["build.gradle", "build.gradle.kts"];
pub const GRADLE_SCRIPT_SUFFIXES: [&str; 2] = [".gradle", ".gradle.kts"];
pub const CONAN_MANIFEST: &str = "conanfile.txt";
pub const CONAN_RECIPE: &str = "conanfile.py";
pub const CONAN_LOCK: &str = "conan.lock";
pub const VCPKG_MANIFEST: &str = "vcpkg.json";
pub const VCPKG_CONFIGURATION: &str = "vcpkg-configuration.json";
pub const SBOM_FILE: &str = "bom.json";
pub const SBOM_SUFFIXES: [&str; 2] = [".cdx.json", ".spdx.json"];
pub const UNKNOWN_DEPENDENCY_VERSION: &str = "unknown";
const PYTHON_NAME_SEPARATORS: [char; 3] = ['-', '_', '.'];

pub const DEPENDENCY_ECOSYSTEMS: [Ecosystem; DEPENDENCY_ECOSYSTEM_COUNT] = [
    Ecosystem::Npm,
    Ecosystem::CratesIo,
    Ecosystem::NuGet,
    Ecosystem::PyPi,
    Ecosystem::Go,
    Ecosystem::Maven,
    Ecosystem::Conan,
    Ecosystem::Vcpkg,
    Ecosystem::Other,
];

pub const UNCOUNTED_SBOM_DIRECTORIES: [&str; 6] =
    ["node_modules", "vendor", "target", "testdata", "fixtures", "third_party"];

pub fn is_project_sbom(path: &str) -> bool {
    is_sbom_file(path)
        && !path.rsplit('/').skip(1).any(|part| UNCOUNTED_SBOM_DIRECTORIES.contains(&part))
}

pub fn known_version(version: &str) -> Option<&str> {
    Some(version).filter(|version| *version != UNKNOWN_DEPENDENCY_VERSION)
}

pub fn is_sbom_file(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|name| {
        name == SBOM_FILE || SBOM_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
    })
}

pub fn notice_blocks(manifest: &str) -> bool {
    !is_sbom_file(manifest)
        && manifest
            .rsplit('/')
            .next()
            .is_none_or(|name| name != CONAN_RECIPE && !Ecosystem::Maven.owns_file(name))
}

impl Ecosystem {
    pub fn name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::CratesIo => "cratesIo",
            Self::NuGet => "nuget",
            Self::PyPi => "pypi",
            Self::Go => "go",
            Self::Maven => "maven",
            Self::Conan => "conan",
            Self::Vcpkg => "vcpkg",
            Self::Other => "other",
        }
    }

    pub fn osv_name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::CratesIo => "crates.io",
            Self::NuGet => "NuGet",
            Self::PyPi => "PyPI",
            Self::Go => "Go",
            Self::Maven => "Maven",
            Self::Conan => "ConanCenter",
            Self::Vcpkg => "vcpkg",
            Self::Other => "Other",
        }
    }

    pub fn is_manifest(self, file_name: &str) -> bool {
        match self {
            Self::Npm => file_name == "package.json",
            Self::CratesIo => file_name == "Cargo.toml",
            Self::NuGet => NUGET_PROJECT_SUFFIXES.iter().any(|suffix| file_name.ends_with(suffix)),
            Self::PyPi => {
                file_name == PYTHON_PROJECT_FILE
                    || (file_name.starts_with(PYTHON_REQUIREMENTS_PREFIX)
                        && file_name.ends_with(PYTHON_REQUIREMENTS_SUFFIX))
            }
            Self::Go => file_name == GO_MANIFEST,
            Self::Maven => {
                file_name == MAVEN_MANIFEST
                    || file_name == GRADLE_CATALOG
                    || GRADLE_LOCKS.contains(&file_name)
                    || GRADLE_BUILDS.contains(&file_name)
            }
            Self::Conan => file_name == CONAN_MANIFEST || file_name == CONAN_RECIPE,
            Self::Vcpkg => file_name == VCPKG_MANIFEST,
            Self::Other => is_sbom_file(file_name),
        }
    }

    pub fn owns_file(self, file_name: &str) -> bool {
        self.is_manifest(file_name)
            || (self == Self::NuGet && file_name == NUGET_CENTRAL_FILE)
            || (self == Self::Go && file_name == GO_WORK_FILE)
            || (self == Self::Maven
                && (file_name == MAVEN_SETTINGS
                    || GRADLE_SCRIPT_SUFFIXES.iter().any(|suffix| file_name.ends_with(suffix))))
            || (self == Self::Conan && file_name == CONAN_LOCK)
            || (self == Self::Vcpkg && file_name == VCPKG_CONFIGURATION)
    }

    pub fn has_public_data(self) -> bool {
        match self {
            Self::Npm | Self::CratesIo | Self::NuGet | Self::PyPi | Self::Go | Self::Maven => true,
            Self::Conan | Self::Vcpkg | Self::Other => false,
        }
    }

    pub fn rewrites_manifests(self) -> bool {
        match self {
            Self::Npm | Self::CratesIo => true,
            Self::NuGet
            | Self::PyPi
            | Self::Go
            | Self::Maven
            | Self::Conan
            | Self::Vcpkg
            | Self::Other => false,
        }
    }

    pub fn package_key(self, name: &str) -> String {
        let lowercase = name.to_ascii_lowercase();
        match self {
            Self::Npm | Self::NuGet | Self::Conan | Self::Vcpkg => lowercase,
            Self::CratesIo => lowercase.replace('_', "-"),
            Self::PyPi => lowercase
                .split(PYTHON_NAME_SEPARATORS)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("-"),
            Self::Go | Self::Maven | Self::Other => name.to_owned(),
        }
    }

    pub fn same_package(self, left: &str, right: &str) -> bool {
        match self {
            Self::PyPi => self.package_key(left) == self.package_key(right),
            Self::Npm
            | Self::CratesIo
            | Self::NuGet
            | Self::Go
            | Self::Maven
            | Self::Conan
            | Self::Vcpkg
            | Self::Other => left == right,
        }
    }

    pub fn version(self, raw: &str) -> Option<PackageVersion> {
        match self {
            Self::Npm | Self::CratesIo => semver::Version::parse(raw).ok().map(Into::into),
            Self::NuGet => nuget_version(raw),
            Self::PyPi => python_version(raw),
            Self::Go => go_version(raw),
            Self::Maven => maven_version(raw),
            Self::Conan | Self::Vcpkg | Self::Other => plain_version(raw),
        }
    }

    pub fn advisory_version(self, raw: &str, kind: AdvisoryRangeKind) -> Option<PackageVersion> {
        match self {
            Self::Npm | Self::CratesIo => parse_advisory_version(raw, kind).ok().map(Into::into),
            Self::NuGet
            | Self::PyPi
            | Self::Go
            | Self::Maven
            | Self::Conan
            | Self::Vcpkg
            | Self::Other => self.version(raw),
        }
    }
}

fn ecosystems_before_recording() -> Vec<Ecosystem> {
    vec![Ecosystem::Npm, Ecosystem::CratesIo]
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum PackageSource {
    Registry,
    Git,
    Path,
    PrivateRegistry,
    Unsupported,
}

impl PackageSource {
    pub fn name(self) -> &'static str {
        match self {
            Self::Registry => "registry",
            Self::Git => "git",
            Self::Path => "path",
            Self::PrivateRegistry => "privateRegistry",
            Self::Unsupported => "unsupported",
        }
    }

    pub fn is_public_registry(self) -> bool {
        matches!(self, Self::Registry)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct TransmittablePackageName(String);

impl TransmittablePackageName {
    pub fn try_from_identity(identity: &DependencyIdentity) -> Result<Self> {
        if !identity.source.is_public_registry() {
            return Err(rejected(DependencyInsightsRejection::PrivateSourceNotTransmittable {
                package_source: identity.source.name().to_owned(),
            }));
        }
        Ok(Self(identity.name.clone()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyIdentity {
    pub ecosystem: Ecosystem,
    pub name: String,
    pub alias_of: Option<String>,
    pub source: PackageSource,
    pub version: Option<String>,
    pub manifest_path: String,
    pub workspace_root: String,
}

impl DependencyIdentity {
    pub fn locked_name(&self) -> &str {
        match &self.alias_of {
            Some(target) => target,
            None => &self.name,
        }
    }

    pub fn has_release_source(&self) -> bool {
        self.source.is_public_registry()
            && self.ecosystem.has_public_data()
            && !is_sbom_file(&self.manifest_path)
    }

    pub fn rewritable(&self) -> bool {
        self.ecosystem.rewrites_manifests() && !is_sbom_file(&self.manifest_path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceSpan {
    pub byte_start: u32,
    pub byte_end: u32,
    pub line: u32,
    pub column: u32,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ConstraintKind {
    Exact,
    Caret,
    Tilde,
    Range,
    Wildcard,
    Workspace,
    Inherited,
    Unparsed,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeclaredConstraint {
    pub raw: String,
    pub span: Option<SourceSpan>,
    pub kind: ConstraintKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedVersion {
    pub version: String,
    pub span: Option<SourceSpan>,
    pub lockfile_path: String,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ResolutionState {
    Resolved,
    Unresolved,
    UnsupportedSource,
    LockfileMissing,
    LockfileMalformed,
}

const RESOLUTION_RESOLVED: &str = "resolved";
const RESOLUTION_UNRESOLVED: &str = "unresolved";
const RESOLUTION_UNSUPPORTED_SOURCE: &str = "unsupported source";
const RESOLUTION_LOCKFILE_MISSING: &str = "lockfile missing";
const RESOLUTION_LOCKFILE_MALFORMED: &str = "lockfile malformed";

impl std::fmt::Display for ResolutionState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Resolved => RESOLUTION_RESOLVED,
            Self::Unresolved => RESOLUTION_UNRESOLVED,
            Self::UnsupportedSource => RESOLUTION_UNSUPPORTED_SOURCE,
            Self::LockfileMissing => RESOLUTION_LOCKFILE_MISSING,
            Self::LockfileMalformed => RESOLUTION_LOCKFILE_MALFORMED,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdvisoryIdentifier {
    pub primary: String,
    pub aliases: Vec<String>,
}

impl AdvisoryIdentifier {
    pub fn canonical<I: IntoIterator<Item = String>>(primary: &str, aliases: I) -> Self {
        let ordered: std::collections::BTreeSet<String> =
            aliases.into_iter().filter(|alias| alias != primary).collect();
        Self { primary: primary.to_owned(), aliases: ordered.into_iter().collect() }
    }

    pub fn matches(&self, identifier: &str) -> bool {
        self.primary == identifier || self.aliases.iter().any(|alias| alias == identifier)
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum AdvisorySeverityScale {
    Cvss3,
    Cvss4,
    EcosystemSpecific,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum AdvisorySeverity {
    Known { scale: AdvisorySeverityScale, vector: String },
    Unavailable,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum AdvisoryRangeKind {
    Semver,
    Ecosystem,
}

const TWO_PART_VERSION_COMPONENTS: usize = 2;

pub fn parse_advisory_version(
    raw: &str,
    kind: AdvisoryRangeKind,
) -> std::result::Result<semver::Version, semver::Error> {
    if kind == AdvisoryRangeKind::Ecosystem
        && raw.split('.').count() == TWO_PART_VERSION_COMPONENTS
        && raw
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        semver::Version::parse(&format!("{raw}.0"))
    } else {
        semver::Version::parse(raw)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdvisoryVersionRange {
    pub kind: AdvisoryRangeKind,
    pub last_affected: Option<String>,
    pub limit: Option<String>,
    pub introduced: String,
    pub fixed: Option<String>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum AdvisoryNotice {
    Unmaintained,
    Unsound,
    Notice,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdvisoryFinding {
    pub identifier: AdvisoryIdentifier,
    pub affected_ranges: Vec<AdvisoryVersionRange>,
    pub affected_versions: Vec<String>,
    pub fixed_versions: Vec<String>,
    pub severity: AdvisorySeverity,
    pub summary: String,
    pub links: Vec<String>,
    pub source_licence: String,
    pub withdrawn: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<AdvisoryNotice>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ReleaseState {
    Known,
    Unknown,
    Offline,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseAvailability {
    pub latest_within_constraint: Option<String>,
    pub latest_stable_overall: Option<String>,
    pub major_upgrade: bool,
    pub state: ReleaseState,
    pub latest_release_day: Option<i64>,
    pub release_days: std::collections::BTreeMap<String, i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

impl Default for ReleaseAvailability {
    fn default() -> Self {
        Self {
            latest_within_constraint: None,
            latest_stable_overall: None,
            major_upgrade: false,
            state: ReleaseState::Unknown,
            latest_release_day: None,
            release_days: std::collections::BTreeMap::new(),
            license: None,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum DependencyInsightStatus {
    Clear,
    Vulnerable,
    Unknown,
    Unsupported,
    Stale,
    Offline,
    Failed,
}

impl DependencyInsightStatus {
    pub fn headline(self) -> &'static str {
        match self {
            Self::Clear => DEPENDENCY_CLEAR_STATUS_COPY,
            Self::Vulnerable => "Known vulnerabilities found",
            Self::Unknown => "Vulnerability status unknown",
            Self::Unsupported => "This dependency source cannot be analysed",
            Self::Stale => "Advisory data is out of date",
            Self::Offline => "Advisory data is not downloaded yet",
            Self::Failed => "Dependency analysis failed",
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum AdvisoryFreshness {
    Fresh,
    Stale,
    Absent,
    Invalid,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum AdvisorySourceKind {
    OsvBulkExport,
}

impl AdvisorySourceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::OsvBulkExport => OSV_BULK_EXPORT_SOURCE_NAME,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdvisoryProvenance {
    pub source: AdvisorySourceKind,
    pub bundle_revision_sha256: Option<String>,
    pub fetched_at_millis: Option<i64>,
    pub freshness: AdvisoryFreshness,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdvisoryBundleProvenance {
    pub ecosystem: Ecosystem,
    pub provenance: AdvisoryProvenance,
}

impl Default for AdvisoryProvenance {
    fn default() -> Self {
        Self {
            source: AdvisorySourceKind::OsvBulkExport,
            bundle_revision_sha256: None,
            fetched_at_millis: None,
            freshness: AdvisoryFreshness::Absent,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum DependencyInsightFailureReason {
    RejectedAdvisoryRecords { identifiers: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AdvisoryRejectionCode {
    AdvisoryRecordInvalid,
}

impl AdvisoryRejectionCode {
    pub fn name(self) -> &'static str {
        match self {
            Self::AdvisoryRecordInvalid => "advisoryRecordInvalid",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RejectedAdvisoryPackage {
    pub ecosystem: Ecosystem,
    pub name: String,
    pub identifier: String,
    pub reason_code: AdvisoryRejectionCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DependencyUnsupportedReason {
    RegistryNotDeclared,
    RegistryConfigurationInvalid,
    RegistryRedirected,
    TransitiveVersionNotSemver,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyInsight {
    pub identity: DependencyIdentity,
    pub declared: DeclaredConstraint,
    pub resolved: Option<ResolvedVersion>,
    pub resolution_state: ResolutionState,
    pub unsupported_reason: Option<DependencyUnsupportedReason>,
    pub failure_reason: Option<DependencyInsightFailureReason>,
    pub findings: Vec<AdvisoryFinding>,
    pub releases: ReleaseAvailability,
    pub provenance: AdvisoryProvenance,
    pub status: DependencyInsightStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyComparison {
    pub base_provenance: Vec<AdvisoryBundleProvenance>,
    pub head_provenance: Vec<AdvisoryBundleProvenance>,
    pub introduced: Vec<AdvisoryIdentifier>,
    pub fixed: Vec<AdvisoryIdentifier>,
    pub unchanged: Vec<AdvisoryIdentifier>,
    pub added: Vec<DependencyIdentity>,
    pub removed: Vec<DependencyIdentity>,
    pub incomparable: Vec<DependencyIdentity>,
    pub incomplete: Option<DependencyReadLimit>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum DependencyRelation {
    Direct,
    Transitive { depth: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyRequirement {
    pub name: String,
    pub source: PackageSource,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyNode {
    pub identity: DependencyIdentity,
    pub resolved_version: String,
    pub relation: DependencyRelation,
    pub requires: Vec<DependencyRequirement>,
    pub used_by: u32,
    pub used_in: Vec<u32>,
    pub manifest: String,
    pub lockfile: Option<String>,
    pub span: Option<SourceSpan>,
    pub license: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyInventory {
    pub revision_oid: String,
    pub ecosystems: Vec<Ecosystem>,
    pub manifests: Vec<String>,
    pub nodes: Vec<DependencyNode>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub packages: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyDelta {
    pub identity: DependencyIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub introduced: Vec<AdvisoryIdentifier>,
    pub fixed: Vec<AdvisoryIdentifier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<crate::DependencyLicense>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyInventoryDiff {
    pub comparison: DependencyComparison,
    pub changed: Vec<DependencyDelta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub licenses_not_judged: Vec<DependencyIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licenses_unread: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny_toml_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyOrigin {
    pub identity: DependencyIdentity,
    pub commit_oid: String,
    pub summary: String,
    pub author_time: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DependencyUnavailable {
    Path,
    Repository,
    Revision,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyInventoryRead {
    pub inventory: DependencyInventory,
    pub direct: Vec<DependencyInsight>,
    pub incomplete: Option<DependencyReadLimit>,
    pub notices: Vec<DependencyNotice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub license_concerns: Vec<crate::PackageLicenseConcern>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum DependencyNotice {
    AmbiguousLockfiles { manifest: String, lockfiles: Vec<String> },
    UnreadableLockfile { manifest: String, lockfile: String, detail: String },
    UnreadableManifest { manifest: String, detail: String },
    UnreadableLicenses { packages: usize, detail: String },
    UnreadableLicenseRules { detail: String },
}

impl DependencyNotice {
    pub fn skipped_file(&self) -> Option<&str> {
        match self {
            Self::UnreadableManifest { manifest, .. } if !notice_blocks(manifest) => Some(manifest),
            _ => None,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum DependencyReadLimit {
    SbomListing,
    IncludedFiles,
    PackageListing,
    Documents,
    TreeListing,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum DependencyInventoryOutcome {
    Ready(Box<DependencyInventoryRead>),
    Unavailable { reason: DependencyUnavailable },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum DependencyOriginOutcome {
    Found(DependencyOrigin),
    Absent,
    Unknown,
    Unavailable { reason: DependencyUnavailable },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct DependencyRevision(String);

impl DependencyRevision {
    pub fn try_new(value: String) -> Result<Self> {
        let ref_name = !value.starts_with(['-', '/', '.'])
            && !value.ends_with(['/', '.'])
            && !value.contains("..")
            && !value.contains("//")
            && !value.contains("@{")
            && value != "@"
            && !value.chars().any(|c| c.is_control() || FORBIDDEN_REVISION_CHARACTERS.contains(&c))
            && value.split('/').all(|part| !part.starts_with('.') && !part.ends_with(".lock"));
        if value.is_empty() || value.len() > MAX_DEPENDENCY_REVISION_BYTES || !ref_name {
            return Err(rejected(DependencyInsightsRejection::AdvisoryRecordInvalid {
                identifier: INVALID_REVISION.to_owned(),
                detail: INVALID_REVISION.to_owned(),
            }));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> serde::Deserialize<'de> for DependencyRevision {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Self::try_new(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyAnalysisScope {
    pub selection_id: String,
    pub generation: u32,
    pub head_revision: String,
    pub base_revision: Option<String>,
    pub ecosystems: Vec<Ecosystem>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyInsightSelector {
    pub identity: DependencyIdentity,
    pub version: Option<String>,
}

impl DependencyInsightSelector {
    pub fn validated(&self) -> Result<&Self> {
        let identity = &self.identity;
        let bounded = |value: &str, limit: usize| {
            !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
        };
        let relative = |value: &str, empty: bool| {
            (empty && value.is_empty())
                || (bounded(value, MAX_DEPENDENCY_PATH_BYTES)
                    && !value.contains(['\\', ':'])
                    && value.split('/').all(|part| !part.is_empty() && part != "." && part != ".."))
        };
        if !bounded(&identity.name, MAX_DEPENDENCY_NAME_BYTES)
            || identity
                .alias_of
                .as_ref()
                .is_some_and(|name| !bounded(name, MAX_DEPENDENCY_NAME_BYTES))
            || !relative(&identity.manifest_path, false)
            || !relative(&identity.workspace_root, true)
            || self
                .version
                .as_ref()
                .is_some_and(|version| !bounded(version, MAX_DEPENDENCY_VERSION_BYTES))
        {
            return Err(rejected(DependencyInsightsRejection::AdvisoryRecordInvalid {
                identifier: INVALID_SELECTOR.to_owned(),
                detail: INVALID_SELECTOR.to_owned(),
            }));
        }
        Ok(self)
    }

    pub fn matches(&self, insight: &DependencyInsight) -> bool {
        self.identity == insight.identity
            && self.version.as_deref()
                == insight.resolved.as_ref().map(|resolved| resolved.version.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyInsightReport {
    pub schema_version: u32,
    pub scope: DependencyAnalysisScope,
    pub insights: Vec<DependencyInsight>,
    pub provenance: Vec<AdvisoryBundleProvenance>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EcosystemAdvisoryCount {
    pub ecosystem: Ecosystem,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdvisoryCorpusStatus {
    pub provenance: AdvisoryProvenance,
    pub record_count: u64,
    pub occupied_bytes: u64,
    pub budget_bytes: u64,
    pub counts_by_ecosystem: Vec<EcosystemAdvisoryCount>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EcosystemCorpusStatus {
    pub ecosystem: Ecosystem,
    pub status: AdvisoryCorpusStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CorpusSyncFailureReason {
    Download,
    Install,
    Worker,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CorpusSyncFailure {
    pub ecosystem: Ecosystem,
    pub reason: CorpusSyncFailureReason,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdvisoryCorpusSyncOutcome {
    pub status: AdvisoryCorpusStatus,
    pub ecosystems: Vec<EcosystemCorpusStatus>,
    pub imported: Vec<Ecosystem>,
    pub failures: Vec<CorpusSyncFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncAdvisoryCorpusRequest {
    pub ecosystems: Vec<Ecosystem>,
    pub budget_bytes: u64,
    pub force: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DependencyNetworkMode {
    #[default]
    Offline,
    Online,
}

impl DependencyNetworkMode {
    pub const fn is_online(self) -> bool {
        matches!(self, Self::Online)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DependencyInsightSettings {
    pub network_mode: DependencyNetworkMode,
    pub enabled_ecosystems: Vec<Ecosystem>,
    #[serde(default = "ecosystems_before_recording")]
    pub known_ecosystems: Vec<Ecosystem>,
    pub sync_cadence_hours: u32,
    pub corpus_budget_bytes: u64,
}

impl Default for DependencyInsightSettings {
    fn default() -> Self {
        Self {
            network_mode: DependencyNetworkMode::default(),
            enabled_ecosystems: DEPENDENCY_ECOSYSTEMS.to_vec(),
            known_ecosystems: DEPENDENCY_ECOSYSTEMS.to_vec(),
            sync_cadence_hours: DEFAULT_ADVISORY_SYNC_CADENCE_HOURS,
            corpus_budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        }
    }
}

impl serde::Serialize for DependencyInsightSettings {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for DependencyInsightSettings {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let mut settings = Self::deserialize(deserializer)?;
        for ecosystem in DEPENDENCY_ECOSYSTEMS {
            if !settings.known_ecosystems.contains(&ecosystem)
                && !settings.enabled_ecosystems.contains(&ecosystem)
            {
                settings.enabled_ecosystems.push(ecosystem);
            }
        }
        settings.known_ecosystems = DEPENDENCY_ECOSYSTEMS.to_vec();
        Ok(settings)
    }
}

fn rejected(reason: DependencyInsightsRejection) -> Error {
    Error::DependencyInsights { reason }
}

impl DependencyInsightSettings {
    pub fn validated(&self) -> Result<&Self> {
        let canonical = self
            .enabled_ecosystems
            .iter()
            .zip(self.enabled_ecosystems.iter().skip(1))
            .all(|(earlier, later)| earlier < later);
        if !canonical {
            return Err(rejected(DependencyInsightsRejection::EnabledEcosystemsNotCanonical));
        }
        if self.corpus_budget_bytes < MIN_ADVISORY_CORPUS_BYTES
            || self.corpus_budget_bytes > MAX_ADVISORY_CORPUS_BYTES
        {
            return Err(rejected(DependencyInsightsRejection::CorpusBudgetOutOfRange {
                bytes: self.corpus_budget_bytes,
                minimum: MIN_ADVISORY_CORPUS_BYTES,
                maximum: MAX_ADVISORY_CORPUS_BYTES,
            }));
        }
        if self.sync_cadence_hours < MIN_ADVISORY_SYNC_CADENCE_HOURS
            || self.sync_cadence_hours > MAX_ADVISORY_SYNC_CADENCE_HOURS
        {
            return Err(rejected(DependencyInsightsRejection::SyncCadenceOutOfRange {
                hours: self.sync_cadence_hours,
                minimum: MIN_ADVISORY_SYNC_CADENCE_HOURS,
                maximum: MAX_ADVISORY_SYNC_CADENCE_HOURS,
            }));
        }
        Ok(self)
    }

    pub fn ecosystem_enabled(&self, ecosystem: Ecosystem) -> Result<()> {
        if self.enabled_ecosystems.contains(&ecosystem) {
            return Ok(());
        }
        Err(rejected(DependencyInsightsRejection::EcosystemDisabled {
            ecosystem: ecosystem.name().to_owned(),
        }))
    }
}

impl DependencyAnalysisScope {
    pub fn validate_selection(&self) -> Result<()> {
        if self.selection_id.is_empty()
            || self.selection_id.len() > MAX_DEPENDENCY_SELECTION_ID_BYTES
            || !self
                .selection_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            || self.generation == 0
        {
            return Err(rejected(DependencyInsightsRejection::AdvisoryRecordInvalid {
                identifier: INVALID_SELECTION.to_owned(),
                detail: INVALID_SELECTION.to_owned(),
            }));
        }
        Ok(())
    }

    pub fn validated(&self, schema_version: u32) -> Result<&Self> {
        if schema_version != DEPENDENCY_INSIGHTS_SCHEMA_VERSION {
            return Err(rejected(DependencyInsightsRejection::UnsupportedSchemaVersion {
                version: schema_version,
            }));
        }
        self.validate_selection()?;
        let canonical = self
            .ecosystems
            .iter()
            .zip(self.ecosystems.iter().skip(1))
            .all(|(earlier, later)| earlier < later);
        if !canonical {
            return Err(rejected(DependencyInsightsRejection::EnabledEcosystemsNotCanonical));
        }
        Ok(self)
    }
}

impl AdvisoryProvenance {
    pub fn freshness_at(&self, now_millis: i64, horizon_hours: u32) -> AdvisoryFreshness {
        let Some(fetched_at_millis) = self.fetched_at_millis else {
            return AdvisoryFreshness::Absent;
        };
        if fetched_at_millis.is_negative() || fetched_at_millis > now_millis {
            return AdvisoryFreshness::Invalid;
        }
        let elapsed_millis = now_millis.saturating_sub(fetched_at_millis);
        let horizon_millis = i64::from(horizon_hours).saturating_mul(MILLIS_PER_HOUR);
        if elapsed_millis > horizon_millis {
            AdvisoryFreshness::Stale
        } else {
            AdvisoryFreshness::Fresh
        }
    }
}

const MILLIS_PER_HOUR: i64 = 3_600_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvisoryPackage {
    pub name: String,
    pub finding: AdvisoryFinding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvisoryChanges {
    pub revision: String,
    pub base_revision: String,
    pub fetched_at_millis: i64,
    pub identifiers: std::collections::BTreeSet<String>,
    pub packages: Vec<AdvisoryPackage>,
    pub rejected: Vec<RejectedAdvisoryPackage>,
    pub rejected_records: u64,
}

const MAX_REJECTED_RECORDS_PERMILLE: u64 = 20;
const PERMILLE_DENOMINATOR: u64 = 1_000;

pub fn advisory_rejections_exceed(accepted: u64, rejected: u64) -> bool {
    let total = accepted.saturating_add(rejected);
    total == 0
        || rejected.saturating_mul(PERMILLE_DENOMINATOR)
            > total.saturating_mul(MAX_REJECTED_RECORDS_PERMILLE)
}
