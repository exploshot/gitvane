use crate::VerifiedDaemonArtifact;
use crate::VerifiedResourceBundle;
use shared_errors::RemoteConnectError as Error;
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
};
use std::sync::Arc;

type Result<T> = std::result::Result<T, Error>;

pub struct DeploymentConsentToken {
    request: RemoteDeploymentConsentRequest,
}

impl DeploymentConsentToken {
    pub(crate) fn ensure_target(
        &self,
        host: &str,
        user: Option<&str>,
        port: u16,
        proxy_command: Option<&str>,
        proxy_jump: Option<&str>,
    ) -> Result<()> {
        if self.request.host() != host
            || self.request.user() != user
            || self.request.port() != port
            || self.request.proxy_command() != proxy_command
            || self.request.proxy_jump() != proxy_jump
        {
            return Err(Error::ConsentMissing);
        }
        Ok(())
    }

    pub(crate) fn ensure_artifact(&self, artifact: &VerifiedDaemonArtifact) -> Result<()> {
        let offered = RemoteConsentArtifact::from_manifest(artifact.manifest())?;
        if !self.request.artifacts().contains(&offered) {
            return Err(Error::ConsentArtifactUnapproved);
        }
        Ok(())
    }

    pub(crate) fn ensure_resources(&self, bundle: &VerifiedResourceBundle) -> Result<()> {
        for resource in bundle.consent_resources() {
            if !self.request.resources().contains(&resource) {
                return Err(Error::ConsentArtifactUnapproved);
            }
        }
        Ok(())
    }
}

pub trait DaemonDeploymentConsent: Send + Sync {
    fn evaluate(&self, request: &RemoteDeploymentConsentRequest) -> Result<()>;

    fn still_granted(&self, request: &RemoteDeploymentConsentRequest) -> Result<()> {
        self.evaluate(request)
    }

    fn consume_one_connection(&self, _request: &RemoteDeploymentConsentRequest) -> Result<()> {
        Ok(())
    }

    fn authorize_again(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> Result<DeploymentConsentToken> {
        self.still_granted(request)?;
        Ok(DeploymentConsentToken { request: request.clone() })
    }

    fn authorize(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> Result<DeploymentConsentToken> {
        self.evaluate(request)?;
        Ok(DeploymentConsentToken { request: request.clone() })
    }
}

pub fn daemon_deployment_consent_request(
    target: RemoteDeploymentTarget,
    artifacts: &[Arc<VerifiedDaemonArtifact>],
) -> Result<RemoteDeploymentConsentRequest> {
    let mut described = Vec::with_capacity(artifacts.len());
    for artifact in artifacts {
        described.push(RemoteConsentArtifact::from_manifest(artifact.manifest())?);
    }
    RemoteDeploymentConsentRequest::new(target, described)
}
