mod http;
mod payload;

pub use http::{
    MAX_RELEASE_RESPONSE_BYTES, RELEASE_ORIGIN_ALLOWLIST, RELEASE_USER_AGENT,
    RegistryReleaseTransport, ReleaseBody, ReleaseHttp, ReleaseHttpFuture, ReleaseHttpRequest,
    ReleaseResponse, ReqwestReleaseHttp, release_retry_delay_seconds,
};

pub use payload::{MAX_RELEASE_JSON_DEPTH, MAX_RELEASE_RECORDS};

use std::future::Future;
use std::pin::Pin;

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    DependencyIdentity, DependencyInsightSettings, Ecosystem, MAX_DEPENDENCY_NAME_BYTES,
    MAX_DEPENDENCY_VERSION_BYTES, RegistryReleases, ReleaseAvailability, ReleaseState,
    TransmittablePackageName,
};

pub struct ReleaseRequest {
    ecosystem: Ecosystem,
    package: TransmittablePackageName,
    constraint: ReleaseConstraint,
    installed: Option<semver::Version>,
}

impl ReleaseRequest {
    fn authorized(
        settings: &DependencyInsightSettings,
        identity: &DependencyIdentity,
        constraint: &str,
        installed: Option<&str>,
    ) -> Result<Self> {
        if !settings.online_scan_enabled || settings.offline_only {
            return Err(Error::DependencyInsights {
                reason: DependencyInsightsRejection::OnlineScanDisabled,
            });
        }
        settings.validated()?.ecosystem_enabled(identity.ecosystem)?;
        if !identity.source.is_public_registry() {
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

pub type DatedReleaseFuture<'a> =
    Pin<Box<dyn Future<Output = Result<RegistryReleases>> + Send + 'a>>;

pub trait ReleaseTransport: Send + Sync {
    fn lookup(&self, request: ReleaseRequest) -> ReleaseFuture<'_>;

    fn lookup_dated(&self, request: ReleaseRequest) -> DatedReleaseFuture<'_> {
        let lookup = self.lookup(request);
        Box::pin(async move {
            lookup.await.map(|availability| RegistryReleases {
                availability,
                ..RegistryReleases::default()
            })
        })
    }
}

pub async fn lookup_release(
    settings: &DependencyInsightSettings,
    identity: &DependencyIdentity,
    constraint: &str,
    installed: Option<&str>,
    transport: &dyn ReleaseTransport,
) -> Result<ReleaseAvailability> {
    lookup_release_dated(settings, identity, constraint, installed, transport)
        .await
        .map(|releases| releases.availability)
}

pub async fn lookup_release_dated(
    settings: &DependencyInsightSettings,
    identity: &DependencyIdentity,
    constraint: &str,
    installed: Option<&str>,
    transport: &dyn ReleaseTransport,
) -> Result<RegistryReleases> {
    let request = ReleaseRequest::authorized(settings, identity, constraint, installed)?;
    if matches!(request.constraint, ReleaseConstraint::Unsupported(_)) {
        return Ok(RegistryReleases {
            availability: ReleaseAvailability {
                state: ReleaseState::Unsupported,
                ..ReleaseAvailability::default()
            },
            ..RegistryReleases::default()
        });
    }
    if request.installed.is_none() {
        return Ok(RegistryReleases::default());
    }
    transport.lookup_dated(request).await
}

fn rejected(reason: DependencyInsightsRejection) -> Error {
    Error::DependencyInsights { reason }
}

const MAX_CRATE_NAME_BYTES: usize = 64;
const MAX_NPM_NAME_BYTES: usize = 214;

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
}

impl ReleaseConstraint {
    fn parse(ecosystem: Ecosystem, value: &str) -> Result<Self> {
        if value.len() > MAX_DEPENDENCY_VERSION_BYTES {
            return Err(payload::invalid(ecosystem, INVALID_RELEASE_CONSTRAINT));
        }
        if value.trim().is_empty() {
            return Ok(Self::Unsupported(ecosystem));
        }
        match ecosystem {
            Ecosystem::CratesIo => semver::VersionReq::parse(value)
                .map(Self::Cargo)
                .map_err(|_| Error::Validation { reason: INVALID_RELEASE_CONSTRAINT.to_owned() }),
            Ecosystem::Npm => node_semver::Range::parse(value)
                .map(Self::Npm)
                .map_err(|_| Error::Validation { reason: INVALID_RELEASE_CONSTRAINT.to_owned() }),
        }
    }

    fn matches(&self, version: &semver::Version) -> Result<bool> {
        match self {
            Self::Unsupported(ecosystem) => {
                Err(payload::invalid(*ecosystem, INVALID_RELEASE_CONSTRAINT))
            }
            Self::Cargo(range) => Ok(range.matches(version)),
            Self::Npm(range) => {
                let version = node_semver::Version::parse(version.to_string())
                    .map_err(|_| payload::invalid(Ecosystem::Npm, INVALID_NPM_VERSION))?;
                Ok(range.satisfies(&version))
            }
        }
    }
}
