use providers_remote::{SshHostCapabilities, SshStagingConfig, discover_ssh_host_for_consent};
use shared_errors::RemoteConnectError;
use shared_types::remote_consent::RemoteDeploymentTarget;

pub async fn discover(
    config: &SshStagingConfig,
) -> Result<SshHostCapabilities, RemoteConnectError> {
    let target = RemoteDeploymentTarget::new(
        config.intent.host().to_owned(),
        config.intent.user().map(str::to_owned),
        config.intent.port(),
    )?;
    discover_ssh_host_for_consent(
        &target,
        &target,
        config.ssh_binary.clone(),
        config.known_hosts.clone(),
        &[],
    )
    .await
}
