mod http;
mod payload;

pub use http::{
    RegistryReleaseTransport, ReleaseBody, ReleaseHttp, ReleaseHttpFuture, ReleaseHttpRequest,
    ReleaseResponse, ReqwestReleaseHttp, MAX_RELEASE_RESPONSE_BYTES, RELEASE_ORIGIN_ALLOWLIST,
    RELEASE_USER_AGENT,
};

pub use payload::{MAX_RELEASE_JSON_DEPTH, MAX_RELEASE_RECORDS};

use std::future::Future;
use std::pin::Pin;

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    DependencyIdentity, DependencyInsightSettings, Ecosystem, ReleaseAvailability,
    TransmittablePackageName, MAX_DEPENDENCY_NAME_BYTES,
};

pub struct ReleaseRequest {
    ecosystem: Ecosystem,
    package: TransmittablePackageName,
}

impl ReleaseRequest {
    fn authorized(
        settings: &DependencyInsightSettings,
        identity: &DependencyIdentity,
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

pub trait ReleaseTransport: Send + Sync {
    fn lookup(&self, request: ReleaseRequest) -> ReleaseFuture<'_>;
}

pub async fn lookup_release(
    settings: &DependencyInsightSettings,
    identity: &DependencyIdentity,
    transport: &dyn ReleaseTransport,
) -> Result<ReleaseAvailability> {
    let request = ReleaseRequest::authorized(settings, identity)?;
    transport.lookup(request).await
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
