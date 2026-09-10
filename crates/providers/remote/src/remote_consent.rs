use crate::VerifiedDaemonArtifact;
use shared_errors::RemoteConnectError as Error;
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
};
use std::sync::Arc;

type Result<T> = std::result::Result<T, Error>;

pub struct DeploymentConsentToken(());

pub trait DaemonDeploymentConsent: Send + Sync {
    fn evaluate(&self, request: &RemoteDeploymentConsentRequest) -> Result<()>;

    fn authorize(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> Result<DeploymentConsentToken> {
        self.evaluate(request)?;
        Ok(DeploymentConsentToken(()))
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

pub(crate) fn intent_consent_request(
    intent: &RemoteConnectIntent,
    artifacts: &[Arc<VerifiedDaemonArtifact>],
) -> Result<RemoteDeploymentConsentRequest> {
    let target = RemoteDeploymentTarget::new(
        intent.host().to_owned(),
        intent.user().map(str::to_owned),
        intent.port(),
    )?;
    daemon_deployment_consent_request(target, artifacts)
}
