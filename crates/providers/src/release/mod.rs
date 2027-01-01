mod go_env;
mod http;
mod payload;

pub use go_env::GoEnv;
pub use http::{
    MAX_RELEASE_RESPONSE_BYTES, RELEASE_USER_AGENT, RegistryReleaseTransport, ReleaseBody,
    ReleaseHttp, ReleaseHttpFuture, ReleaseHttpRequest, ReleaseResponse, ReqwestReleaseHttp,
    release_retry_delay_seconds,
};

pub use payload::MAX_RELEASE_JSON_DEPTH;

use std::future::Future;
use std::pin::Pin;

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    DependencyIdentity, DependencyInsightSettings, Ecosystem, MAX_DEPENDENCY_NAME_BYTES,
    MAX_DEPENDENCY_VERSION_BYTES, ReleaseAvailability, ReleaseState, TransmittablePackageName,
};
use shared_types::package_versions::{
    MavenRange, NugetRange, PackageVersion, PythonSpecifiers, maven_coordinates,
};

pub struct ReleaseRequest {
    ecosystem: Ecosystem,
    package: TransmittablePackageName,
    constraint: ReleaseConstraint,
    installed: Option<PackageVersion>,
    include_release_times: bool,
    license_of: Option<String>,
}

impl ReleaseRequest {
    fn authorized(
        settings: &DependencyInsightSettings,
        identity: &DependencyIdentity,
        constraint: &str,
        installed: Option<&str>,
    ) -> Result<Self> {
        if !settings.network_mode.is_online() {
            return Err(Error::DependencyInsights {
                reason: DependencyInsightsRejection::OnlineScanDisabled,
            });
        }
        settings.validated()?.ecosystem_enabled(identity.ecosystem)?;
        if !identity.has_release_source() {
            return Err(Error::DependencyInsights {
                reason: DependencyInsightsRejection::PrivateSourceNotTransmittable {
                    package_source: identity.source.name().to_owned(),
                },
            });
        }
        if identity.name.len() > MAX_DEPENDENCY_NAME_BYTES {
            return Err(Error::DependencyInsights {
                reason: DependencyInsightsRejection::DependencyNameTooLong {
                    length: identity.name.len(),
                    limit: MAX_DEPENDENCY_NAME_BYTES,
                },
            });
        }
        validate_package_name(identity.ecosystem, &identity.name)?;
        Ok(Self {
            constraint: ReleaseConstraint::parse(identity.ecosystem, constraint)?,
            installed: installed
                .map(|version| payload::parse_version(identity.ecosystem, version))
                .transpose()?,
            ecosystem: identity.ecosystem,
            package: TransmittablePackageName::try_from_identity(identity)?,
            include_release_times: false,
            license_of: None,
        })
    }

    pub fn ecosystem(&self) -> Ecosystem {
        self.ecosystem
    }

    pub fn package(&self) -> &TransmittablePackageName {
        &self.package
    }
}

pub type ReleaseFuture<'a> = Pin<Box<dyn Future<Output = Result<ReleaseAvailability>> + Send + 'a>>;

pub trait ReleaseTransport: Send + Sync {
    fn lookup(&self, request: ReleaseRequest) -> ReleaseFuture<'_>;

    fn withholds(&self, _identity: &DependencyIdentity) -> bool {
        false
    }
}

pub async fn lookup_release(
    settings: &DependencyInsightSettings,
    identity: &DependencyIdentity,
    constraint: &str,
    installed: Option<&str>,
    include_release_times: bool,
    transport: &dyn ReleaseTransport,
) -> Result<ReleaseAvailability> {
    let mut request = ReleaseRequest::authorized(settings, identity, constraint, installed)?;
    request.include_release_times = include_release_times;
    if transport.withholds(identity) {
        return Err(rejected(DependencyInsightsRejection::PrivateSourceNotTransmittable {
            package_source: WITHHELD_BY_GO_SETTINGS.to_owned(),
        }));
    }
    if matches!(request.constraint, ReleaseConstraint::Unsupported(_)) {
        return Ok(ReleaseAvailability {
            state: ReleaseState::Unsupported,
            ..ReleaseAvailability::default()
        });
    }
    if request.installed.is_none() {
        return Ok(ReleaseAvailability::default());
    }
    transport.lookup(request).await
}

pub async fn lookup_installed_license(
    settings: &DependencyInsightSettings,
    identity: &DependencyIdentity,
    version: &str,
    transport: &dyn ReleaseTransport,
) -> Result<ReleaseAvailability> {
    let mut request = ReleaseRequest::authorized(settings, identity, "", Some(version))?;
    if !matches!(identity.ecosystem, Ecosystem::PyPi | Ecosystem::Maven)
        || !payload::plain_segment(version)
    {
        return Ok(ReleaseAvailability::default());
    }
    request.license_of = Some(version.to_owned());
    transport.lookup(request).await
}

fn rejected(reason: DependencyInsightsRejection) -> Error {
    Error::DependencyInsights { reason }
}

const WITHHELD_BY_GO_SETTINGS: &str = "goSettings";
const MAX_CRATE_NAME_BYTES: usize = 64;
const MAX_NPM_NAME_BYTES: usize = 214;
const MAX_NUGET_NAME_BYTES: usize = 100;

fn validate_package_name(ecosystem: Ecosystem, name: &str) -> Result<()> {
    let npm_component = |value: &str| {
        !value.is_empty()
            && !value.starts_with(['.', '_'])
            && value.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'-' | b'_' | b'.')
            })
    };
    let valid = match ecosystem {
        Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => false,
        Ecosystem::Go => {
            name.split('/').next().is_some_and(|host| host.contains('.'))
                && name.split('/').all(|element| {
                    !element.is_empty()
                        && !element.starts_with('.')
                        && !element.ends_with('.')
                        && element.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric()
                                || matches!(byte, b'-' | b'_' | b'.' | b'~')
                        })
                })
        }
        Ecosystem::Maven => maven_coordinates(name).is_some(),
        Ecosystem::PyPi => {
            name.starts_with(|first: char| first.is_ascii_alphanumeric())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        }
        Ecosystem::NuGet => {
            name.len() <= MAX_NUGET_NAME_BYTES
                && !name.starts_with(['.', '-'])
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
                && !name.is_empty()
        }
        Ecosystem::CratesIo => {
            name.len() <= MAX_CRATE_NAME_BYTES
                && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        }
        Ecosystem::Npm => {
            name.len() <= MAX_NPM_NAME_BYTES
                && match name.strip_prefix('@') {
                    Some(scoped) => scoped.split_once('/').is_some_and(|(scope, package)| {
                        npm_component(scope) && npm_component(package)
                    }),
                    None => npm_component(name),
                }
        }
    };
    if !valid {
        return Err(rejected(DependencyInsightsRejection::ReleasePackageNameInvalid {
            ecosystem: ecosystem.name().to_owned(),
        }));
    }
    Ok(())
}

const INVALID_RELEASE_CONSTRAINT: &str = "invalid or oversized release constraint";
const INVALID_NPM_VERSION: &str = "invalid npm release version";

enum ReleaseConstraint {
    Unsupported(Ecosystem),
    Cargo(semver::VersionReq),
    Npm(node_semver::Range),
    NuGet(Option<NugetRange>),
    PyPi(Option<PythonSpecifiers>),
    Go(Option<PackageVersion>),
    Maven(Option<MavenRange>),
}

impl ReleaseConstraint {
    fn parse(ecosystem: Ecosystem, value: &str) -> Result<Self> {
        if value.len() > MAX_DEPENDENCY_VERSION_BYTES {
            return Err(payload::invalid(ecosystem, INVALID_RELEASE_CONSTRAINT));
        }
        let open_ended = matches!(ecosystem, Ecosystem::NuGet | Ecosystem::PyPi | Ecosystem::Maven);
        if value.trim().is_empty() && !open_ended {
            return Ok(Self::Unsupported(ecosystem));
        }
        match ecosystem {
            Ecosystem::CratesIo => semver::VersionReq::parse(value)
                .map(Self::Cargo)
                .map_err(|_| Error::Validation { reason: INVALID_RELEASE_CONSTRAINT.to_owned() }),
            Ecosystem::Npm => node_semver::Range::parse(value)
                .map(Self::Npm)
                .map_err(|_| Error::Validation { reason: INVALID_RELEASE_CONSTRAINT.to_owned() }),
            Ecosystem::NuGet => Ok(Self::NuGet(NugetRange::parse(value))),
            Ecosystem::PyPi => Ok(Self::PyPi(PythonSpecifiers::parse(value))),
            Ecosystem::Go => Ok(Self::Go(ecosystem.version(value))),
            Ecosystem::Maven => Ok(Self::Maven(MavenRange::parse(value))),
            Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => {
                Ok(Self::Unsupported(ecosystem))
            }
        }
    }

    fn matches(&self, version: &PackageVersion) -> Result<bool> {
        match self {
            Self::Unsupported(ecosystem) => {
                Err(payload::invalid(*ecosystem, INVALID_RELEASE_CONSTRAINT))
            }
            Self::Cargo(range) => Ok(range.matches(version)),
            Self::NuGet(range) => Ok(range.as_ref().is_some_and(|range| range.matches(version))),
            Self::PyPi(specifiers) => {
                Ok(specifiers.as_ref().is_some_and(|specifiers| specifiers.matches(version)))
            }
            Self::Maven(range) => Ok(range.as_ref().is_some_and(|range| range.matches(version))),
            Self::Go(minimum) => {
                Ok(minimum.as_ref().is_some_and(|minimum| version.continues(minimum)))
            }
            Self::Npm(range) => {
                let version = node_semver::Version::parse(version.to_string())
                    .map_err(|_| payload::invalid(Ecosystem::Npm, INVALID_NPM_VERSION))?;
                Ok(range.satisfies(&version))
            }
        }
    }
}
