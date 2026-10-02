use super::*;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_consent::RemoteConsentArtifact;
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;

const HOST: &str = "approved.example.test";
const OTHER_HOST: &str = "unapproved.example.test";
const USER: &str = "operator";
const PORT: u16 = 2222;
const UID: u32 = 1000;

fn request(host: &str, digest: char) -> RemoteDeploymentConsentRequest {
    let target = RemoteDeploymentTarget::new(host.to_owned(), Some(USER.to_owned()), PORT).unwrap();
    let artifact_target = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => DaemonArtifactTarget::Aarch64AppleDarwin,
        (_, "aarch64") => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        _ => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
    };
    let root = if cfg!(target_os = "macos") { "/private/tmp" } else { "/tmp" };
    let runtime = format!("{root}/gv-{UID}");
    RemoteDeploymentConsentRequest::new(
        target,
        vec![RemoteConsentArtifact {
            target: artifact_target,
            binary_version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol_version: REMOTE_PROTOCOL_VERSION,
            sha256: digest.to_string().repeat(64),
            byte_length: 1,
        }],
    )
    .unwrap()
    .for_discovered_host(artifact_target, UID, &runtime)
    .unwrap()
}

fn service() -> (tempfile::TempDir, DeploymentConsentService) {
    let root = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    (root, DeploymentConsentService::new(database, Vec::new()))
}

#[test]
fn grant_refuses_valid_target_without_a_server_held_preview() {
    let (_root, service) = service();
    let approval = request(HOST, 'a');
    assert!(matches!(
        service.grant(approval.clone()),
        Err(shared_errors::Error::Validation { .. })
    ));
    assert!(matches!(service.evaluate(&approval), Err(RemoteConnectError::ConsentMissing)));
}

#[test]
fn grant_requires_the_exact_preview_and_consumes_it() {
    let (_root, service) = service();
    let preview = request(HOST, 'a');
    service.remember_preview(preview.clone()).unwrap();
    assert!(matches!(
        service.grant(request(HOST, 'b')),
        Err(shared_errors::Error::Validation { .. })
    ));
    assert!(matches!(
        service.grant(request(OTHER_HOST, 'a')),
        Err(shared_errors::Error::Validation { .. })
    ));
    let grant = service.grant(preview.clone()).unwrap();
    assert_eq!(grant.artifacts.len(), preview.artifacts().len());
    assert!(matches!(service.grant(preview), Err(shared_errors::Error::Validation { .. })));
    assert_eq!(service.list().unwrap().grants.len(), 1);
}

#[test]
fn expired_preview_cannot_be_approved() {
    let (_root, service) = service();
    let preview = request(HOST, 'a');
    service.remember_preview(preview.clone()).unwrap();
    service.previews.lock().unwrap().get_mut(&preview.consent_key()).unwrap().created_at =
        Instant::now() - PREVIEW_TTL;
    assert!(matches!(service.grant(preview.clone()), Err(shared_errors::Error::Validation { .. })));
    assert!(matches!(service.evaluate(&preview), Err(RemoteConnectError::ConsentMissing)));
}

#[tokio::test]
async fn preview_rejects_at_capacity_before_discovery() {
    let (_root, service) = service();
    let _occupied = service.preview_capacity.try_acquire_many(MAX_PENDING_PREVIEWS as u32).unwrap();
    let target = RemoteDeploymentTarget::new(HOST.to_owned(), Some(USER.to_owned()), PORT).unwrap();

    let error = service.preview(target).await.unwrap_err();

    assert_eq!(error.code, crate::error::IpcErrorCode::Validation);
    assert_eq!(error.message, format!("validation rejected input: {PREVIEW_UNAVAILABLE}"));
    assert_eq!(service.preview_capacity.available_permits(), 0);
}
