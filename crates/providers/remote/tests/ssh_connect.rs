#![cfg(target_os = "linux")]
use providers_remote::{
    AuthSecret, Cancellation, DAEMON_READY_LINE, DAEMON_READY_NONCE_ENV, DaemonDeploymentConsent,
    DeploymentConsentToken, ReadHandler, RejectedDaemonArtifact, RemoteServer, SshConnectConfig,
    SshStagingConfig, StagedDaemon, TransportLimits, VerifiedDaemonArtifact,
    VerifiedResourceBundle, connect_owned_remote, connect_owned_remote_with_resources,
    daemon_deployment_consent_request, daemon_ready_line, discover_ssh_host, stage_daemon,
    verify_daemon_artifact_bundle,
};
use serde::{Deserialize, Serialize};
use shared_errors::{DaemonArtifactProtocolMismatch, Error, RemoteProtocolRefusal, Result};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
    ResourceBundleStatus,
};
use shared_types::remote_protocol::*;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
#[path = "support/bootstrap.rs"]
mod bootstrap;
#[path = "support/resources.rs"]
mod resources;
#[path = "support/trace_capture.rs"]
mod trace_capture;
const HELPER: &str = "connect_process_helper";
const WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(10);
const GRANT: &str = "coordinator-fixture-grant";
const HOST_GRANT: &str = "coordinator-fixture-host-grant";
const CATALOG_HELD: &str = "catalog-held";
const SUB_FLOOR_GRANT: &str = "short-grant";
const OWNER_BEFORE_TUNNEL_MODE: &str = "ownerbeforetunnel";
const OWNER_BEFORE_TUNNEL_MARKER: &str = "owner-before-tunnel";
const AUTH_FAIL_OWNER_BEFORE_TUNNEL_MODE: &str = "authfail-ownerbeforetunnel";
const DELAYED_READY_MODE: &str = "delayedready";
const INVALID_READY_MODE: &str = "invalidready";
const INVALID_READY_LINE: &[u8] = b"invalid-ready\n";
const STARTUP_OUTPUT: &[u8] = b"GitVane daemon starting\n";
const PRE_READY_OBSERVATION: Duration = Duration::from_secs(5);
const REPEATED_OWNED_ATTEMPTS: usize = 4;
const REPEATED_READ_VALUE: u32 = 284;
const GRANTED_AT: i64 = 1;
const READY_BUDGET_MS: u64 = 30_000;
const OTHER_TARGET_BUNDLE: &str = "other-target-bundle";
const STALE_PROTOCOL_VERSION: u16 = REMOTE_PROTOCOL_VERSION + 1;
fn grant() -> Result<RemoteGrantId> {
    RemoteGrantId::try_from(GRANT.to_owned())
}

fn host_grant() -> Result<RemoteGrantId> {
    RemoteGrantId::try_from(HOST_GRANT.to_owned())
}
#[derive(Clone, Serialize, Deserialize)]
struct Operation {
    value: u32,
}
impl RpcOperation for Operation {
    fn method(&self) -> RpcMethod {
        RpcMethod::RepositoryRead
    }
}
struct Handler {
    root: PathBuf,
    mode: String,
}
impl ReadHandler for Handler {
    type Operation = Operation;
    type Output = u32;
    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        fs::write(self.root.join("authenticated"), b"authenticated").unwrap();
        Ok(())
    }
    fn session_closed(&self, _: &RemoteSessionId) {
        fs::write(self.root.join("client-closed"), b"closed").unwrap();
    }
    fn resolve_grant(&self, request: &RpcRequest<Operation>) -> Result<RemoteGrantId> {
        if request.grant_id.as_str() != GRANT {
            return Err(Error::RemoteTransport { reason: "fixture grant refused" });
        }
        Ok(request.grant_id.clone())
    }
    fn matches_result(&self, operation: &Operation, result: &u32) -> bool {
        operation.value == *result
    }
    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        if self.mode == "heldcatalog" {
            fs::write(self.root.join("catalog-waiting"), b"held").unwrap();
            let end = std::time::Instant::now() + WAIT;
            while !self.root.join("release").exists() && std::time::Instant::now() < end {
                std::thread::sleep(POLL);
            }
            assert!(self.root.join("release").exists());
        }
        let grant_id = grant()?;
        fs::write(self.root.join(CATALOG_HELD), grant_id.as_str()).unwrap();
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: host_grant()?,
            repositories: vec![GrantedRepository {
                grant_id,
                label: ProtocolText::try_from(
                    if self.mode == "labelbad" { "wrong" } else { "Fixture" }.to_owned(),
                )?,
                repository_path: if self.mode == "pathbad" {
                    "/different/repository".to_owned()
                } else {
                    self.root
                        .join("repository")
                        .to_str()
                        .expect("UTF-8 fixture repository path")
                        .to_owned()
                },
            }],
        }))
    }
    async fn execute(&self, request: RpcRequest<Operation>, _: Cancellation) -> Result<u32> {
        fs::write(self.root.join("read-value"), request.params.value.to_string()).unwrap();
        Ok(request.params.value)
    }
}
struct FixtureDeploymentConsent;
impl providers_remote::DaemonDeploymentConsent for FixtureDeploymentConsent {
    fn evaluate(
        &self,
        _: &shared_types::remote_consent::RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), shared_errors::RemoteConnectError> {
        Ok(())
    }
}
struct RecordedDeploymentConsent(RemoteDeploymentConsentGrant);
impl DaemonDeploymentConsent for RecordedDeploymentConsent {
    fn evaluate(
        &self,
        request: &RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), shared_errors::RemoteConnectError> {
        if self.0.authorizes(request) {
            Ok(())
        } else {
            Err(shared_errors::RemoteConnectError::ConsentArtifactUnapproved)
        }
    }
}

fn daemon_only_config(
    fixture: &bootstrap::Fixture,
    status: ResourceBundleStatus,
) -> SshConnectConfig {
    let mut config = config(fixture);
    let target = RemoteDeploymentTarget::new(
        fixture.config.intent.host().to_owned(),
        fixture.config.intent.user().map(str::to_owned),
        fixture.config.intent.port(),
    )
    .unwrap();
    let uid = rustix::process::geteuid().as_raw();
    let host_target = config.artifacts[0].manifest().target();
    let request = daemon_deployment_consent_request(target, &config.artifacts)
        .unwrap()
        .for_discovered_host(host_target, uid, &format!("/tmp/gv-{uid}"))
        .unwrap()
        .with_resource_bundle_status(status);
    let grant = RemoteDeploymentConsentGrant::approve(&request, GRANTED_AT).unwrap();
    config.consent = Arc::new(RecordedDeploymentConsent(grant));
    config
}
fn config(fixture: &bootstrap::Fixture) -> SshConnectConfig {
    assert!(matches!(
        RemoteGrantId::try_from(SUB_FLOOR_GRANT.to_owned()),
        Err(Error::RemoteProtocol { reason: RemoteProtocolRefusal::InvalidIdentifier })
    ));
    grant().unwrap();
    let target = match std::env::consts::ARCH {
        "aarch64" => shared_types::daemon_artifact::DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        "x86_64" => shared_types::daemon_artifact::DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        other => panic!("unsupported {other}"),
    };
    let artifact = Arc::new(
        verify_daemon_artifact_bundle(
            &fixture.root.path().join("bundle"),
            target,
            env!("CARGO_PKG_VERSION"),
        )
        .unwrap(),
    );
    fs::write(
        fixture.root.path().join("shim-executable"),
        std::env::current_exe().unwrap().to_str().unwrap(),
    )
    .unwrap();
    fs::write(fixture.root.path().join("shim-forward-helper"), HELPER).unwrap();
    SshConnectConfig {
        ssh_binary: fixture.config.ssh_binary.clone(),
        known_hosts: fixture.config.known_hosts.clone(),
        artifacts: vec![artifact],
        rejected_artifacts: Vec::new(),
        client_version: ProtocolText::try_from("coordinator-test".to_owned()).unwrap(),
        limits: TransportLimits::default(),
        consent: Arc::new(FixtureDeploymentConsent),
    }
}
#[test]
#[ignore]
fn connect_process_helper() {
    let action = std::env::var("FIXTURE_ACTION").unwrap();
    if action == "tunnel" {
        tunnel();
    } else if action == "--serve-owned" {
        serve();
    } else {
        bootstrap::helper();
    }
}
fn tunnel() {
    let root = PathBuf::from(std::env::var("FIXTURE_ROOT").unwrap());
    let forward = std::env::var("FIXTURE_FORWARD").unwrap();
    let mode = fs::read_to_string(root.join("test-mode")).unwrap();
    let (local, remote) = forward.split_once(':').unwrap();
    fs::write(root.join("forward-target"), remote).unwrap();
    fs::write(root.join("local-socket"), local).unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        use rustix::fs::Mode;
        rustix::process::umask(
            Mode::XUSR
                | Mode::RGRP
                | Mode::WGRP
                | Mode::XGRP
                | Mode::ROTH
                | Mode::WOTH
                | Mode::XOTH,
        );
        let listener = tokio::net::UnixListener::bind(local).unwrap();
        fs::set_permissions(local, fs::Permissions::from_mode(0o600)).unwrap();
        let (mut incoming, _) = listener.accept().await.unwrap();
        fs::write(root.join("forward-attempt"), b"attempted").unwrap();
        let mut outgoing = tokio::time::timeout(WAIT, async {
            loop {
                match tokio::net::UnixStream::connect(remote).await {
                    Ok(stream) => break stream,
                    Err(error) if mode == DELAYED_READY_MODE => panic!("forward refused {error}"),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                        ) =>
                    {
                        tokio::time::sleep(POLL).await
                    }
                    Err(error) => panic!("forward refused {error}"),
                }
            }
        })
        .await
        .unwrap();
        let _copied = tokio::io::copy_bidirectional(&mut incoming, &mut outgoing).await;
        std::future::pending::<()>().await;
    });
}
fn serve() {
    let root = PathBuf::from(std::env::var("FIXTURE_ROOT").unwrap());
    let runtime = PathBuf::from(std::env::var("FIXTURE_RUNTIME").unwrap());
    let mode = fs::read_to_string(root.join("test-mode")).unwrap();
    assert_eq!(fs::read_dir(&runtime).unwrap().count(), 2);
    let mut token: [u8; 32] = fs::read(runtime.join("token")).unwrap().try_into().unwrap();
    if mode == "authfail" || mode == AUTH_FAIL_OWNER_BEFORE_TUNNEL_MODE {
        token[0] ^= 1;
    }
    let stop = Cancellation::default();
    let owner_stop = stop.clone();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        std::io::stdin().read_to_end(&mut bytes).unwrap();
        assert!(bytes.is_empty());
        owner_stop.request();
    });
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async{
        let mut output = unsafe { fs::File::from_raw_fd(3) };
        if mode == DELAYED_READY_MODE {
            output.write_all(STARTUP_OUTPUT).unwrap();
            output.flush().unwrap();
            fs::write(root.join("listener-pending"), b"pending").unwrap();
            tokio::time::timeout(WAIT, async {
                while !root.join("allow-listen").exists() {
                    tokio::time::sleep(POLL).await;
                }
            }).await.unwrap();
        }
        let socket=runtime.join("gitvane.sock");let listener=tokio::net::UnixListener::bind(&socket).unwrap();fs::set_permissions(&socket,fs::Permissions::from_mode(0o600)).unwrap();fs::write(root.join("serving"),b"serving").unwrap();
        let version=if mode=="versionbad"{"wrong"}else{env!("CARGO_PKG_VERSION")};
        let owner_before_tunnel =
            mode == OWNER_BEFORE_TUNNEL_MODE || mode == AUTH_FAIL_OWNER_BEFORE_TUNNEL_MODE;
        let invalid_ready = mode == INVALID_READY_MODE;
        let server=RemoteServer::new(Handler{root:root.clone(),mode},AuthSecret::from_bytes(token),RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),ProtocolText::try_from(version.to_owned()).unwrap(),TransportLimits::default()).unwrap();
        let ready_line = if invalid_ready {
            INVALID_READY_LINE.to_vec()
        } else {
            let nonce = match std::env::var(DAEMON_READY_NONCE_ENV) {
                Ok(nonce) => nonce,
                Err(error) => panic!("missing readiness nonce: {error}"),
            };
            daemon_ready_line(&nonce)
        };
        assert!(output.write_all(&ready_line).is_ok());
        output.flush().unwrap();
        tokio::select!{_ = stop.cancelled()=>(),accepted=listener.accept()=>{let(stream,_)=accepted.unwrap();let _result=server.serve_private_stream(stream).await;}}
        stop.cancelled().await;
        if owner_before_tunnel {
            let local = PathBuf::from(fs::read_to_string(root.join("local-socket")).unwrap());
            assert!(local.exists());
            fs::write(root.join(OWNER_BEFORE_TUNNEL_MARKER), b"observed").unwrap();
        }
        drop(listener);fs::remove_file(socket).unwrap();
    });
    reader.join().unwrap();
    for name in ["token", "config.json"] {
        fs::remove_file(runtime.join(name)).unwrap();
    }
    fs::remove_dir(&runtime).unwrap();
    fs::write(root.join("stopped"), b"stopped").unwrap();
}
#[tokio::test]
async fn repeated_owned_launch_requires_ready_line_before_forwarding_and_authenticates() {
    let invalid_ready = bootstrap::Fixture::new("normal", HELPER);
    fs::write(invalid_ready.root.path().join("test-mode"), INVALID_READY_MODE).unwrap();
    assert!(
        fs::write(invalid_ready.root.path().join("shim-startup-ready"), DAEMON_READY_LINE).is_ok()
    );
    let result = connect_owned_remote::<Operation, u32>(
        config(&invalid_ready),
        invalid_ready.config.intent.clone(),
    )
    .await;
    match result {
        Err(error) => assert!(
            matches!(
                error.without_diagnostics(),
                shared_errors::RemoteConnectError::Timeout {
                    phase: shared_errors::RemoteConnectPhase::Launch,
                    ..
                }
            ),
            "unexpected readiness refusal: {error}"
        ),
        Ok(owned) => {
            owned.shutdown_complete().await.unwrap();
            panic!("daemon with invalid readiness connected");
        }
    }
    assert!(invalid_ready.root.path().join("startup-ready-emitted").exists());
    assert!(invalid_ready.root.path().join("serving").exists());
    assert!(!invalid_ready.root.path().join("forward-target").exists());
    let mut completed = 0;
    for _ in 0..REPEATED_OWNED_ATTEMPTS {
        let fixture = bootstrap::Fixture::new("normal", HELPER);
        fs::write(fixture.root.path().join("test-mode"), DELAYED_READY_MODE).unwrap();
        let intent = fixture.config.intent.clone();
        let settings = config(&fixture);
        let connection = tokio::spawn(connect_owned_remote::<Operation, u32>(settings, intent));
        fixture.marker("listener-pending").await;
        fixture.no_stage().await;
        let forwarded_before_ready =
            tokio::time::timeout(PRE_READY_OBSERVATION, fixture.marker("forward-attempt"))
                .await
                .is_ok();
        let connection_finished_before_ready = connection.is_finished();
        let listener_bound_before_ready = fixture.runtime().join("gitvane.sock").exists();
        fs::write(fixture.root.path().join("allow-listen"), b"allowed").unwrap();
        assert!(!forwarded_before_ready);
        assert!(!connection_finished_before_ready);
        assert!(!listener_bound_before_ready);
        let owned = connection.await.unwrap().unwrap();
        assert!(fixture.root.path().join("forward-attempt").exists());
        assert_eq!(owned.catalog().repositories().len(), 1);
        let grant = owned.catalog().repositories()[0].grant_id().clone();
        let response = owned
            .client()
            .unwrap()
            .request(grant, Operation { value: REPEATED_READ_VALUE })
            .await
            .unwrap();
        match response {
            RpcResponse::Success(success) => assert_eq!(success.result, REPEATED_READ_VALUE),
            _ => panic!("owned read refused"),
        }
        owned.shutdown_complete().await.unwrap();
        completed += 1;
    }
    assert!(completed > 0);
    assert_eq!(completed, REPEATED_OWNED_ATTEMPTS);
}
#[tokio::test]
async fn common_attempt_forwards_prepared_socket_and_authenticates_its_generated_secret() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "normal").unwrap();
    let control = fixture.staged().await;
    control.cleanup().await.unwrap();
    fixture.no_stage().await;
    let owned =
        connect_owned_remote::<Operation, u32>(config(&fixture), fixture.config.intent.clone())
            .await
            .unwrap();
    assert_eq!(owned.catalog().repositories().len(), 1);
    let grant = owned.catalog().repositories()[0].grant_id().clone();
    let response = owned.client().unwrap().request(grant, Operation { value: 284 }).await.unwrap();
    match response {
        RpcResponse::Success(success) => assert_eq!(success.result, 284),
        _ => panic!("populated read required"),
    }
    assert_eq!(fs::read_to_string(fixture.root.path().join("read-value")).unwrap(), "284");
    assert_eq!(
        fs::read_to_string(fixture.root.path().join("forward-target")).unwrap(),
        fixture.runtime().join("gitvane.sock").to_str().unwrap()
    );
    let token = fs::read(fixture.runtime().join("token")).unwrap();
    assert_eq!(token.len(), 32);
    let hex: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
    let commands = fs::read_to_string(fixture.root.path().join("commands")).unwrap();
    assert!(commands.lines().count() > 3);
    assert!(!commands.contains(&hex));
    let local =
        PathBuf::from(fs::read_to_string(fixture.root.path().join("local-socket")).unwrap());
    assert!(local.exists());
    assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 3);
    owned.shutdown().await.unwrap();
    fixture.marker("stopped").await;
    assert!(!fixture.runtime().exists());
    assert!(!local.parent().unwrap().exists());
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn available_guest_bundle_reaches_authenticated_catalog_without_upload() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "normal").unwrap();
    let resource_dir = resources::resource_fixture(fixture.root.path());
    let config = daemon_only_config(&fixture, ResourceBundleStatus::Available);
    let target = config.artifacts[0].manifest().target();
    assert!(VerifiedResourceBundle::inspect(&resource_dir, target).is_ok());
    let owned = connect_owned_remote_with_resources::<Operation, u32>(
        config,
        fixture.config.intent.clone(),
        resource_dir,
    )
    .await
    .unwrap();
    assert_eq!(owned.catalog().repositories().len(), 1);
    // see NGG-1817
    assert_eq!(owned.catalog().resource_bundle_status(), ResourceBundleStatus::Available);
    let commands = fs::read_to_string(fixture.root.path().join("commands")).unwrap();
    assert!(!commands.is_empty());
    assert!(!commands.contains("guest-image/") && !commands.contains("resource_directory_refusal"));
    owned.shutdown().await.unwrap();
    fixture.marker("stopped").await;
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn missing_guest_bundle_connects_and_authenticates_daemon_only() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "normal").unwrap();
    let resources = fixture.root.path().join("empty-resources");
    fs::create_dir(&resources).unwrap();
    let config = daemon_only_config(&fixture, ResourceBundleStatus::Missing);
    let target = config.artifacts[0].manifest().target();
    assert_eq!(
        VerifiedResourceBundle::inspect(&resources, target).err(),
        Some(ResourceBundleStatus::Missing)
    );
    let owned = connect_owned_remote_with_resources::<Operation, u32>(
        config,
        fixture.config.intent.clone(),
        resources,
    )
    .await
    .unwrap();
    assert_eq!(owned.catalog().repositories().len(), 1);
    assert_eq!(owned.catalog().resource_bundle_status(), ResourceBundleStatus::Missing);
    owned.shutdown().await.unwrap();
    fixture.marker("stopped").await;
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn tampered_guest_bundle_connects_and_authenticates_daemon_only() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "normal").unwrap();
    let resources = fixture.root.path().join("tampered-resources");
    let guest = resources.join("guest-image");
    fs::create_dir_all(&guest).unwrap();
    fs::write(guest.join("manifest.json"), b"tampered manifest").unwrap();
    let config = daemon_only_config(&fixture, ResourceBundleStatus::FailedVerification);
    let target = config.artifacts[0].manifest().target();
    let dangling_resources = fixture.root.path().join("dangling-resources");
    std::os::unix::fs::symlink(fixture.root.path().join("absent-resources"), &dangling_resources)
        .unwrap();
    assert_eq!(
        VerifiedResourceBundle::inspect(&dangling_resources, target).err(),
        Some(ResourceBundleStatus::FailedVerification)
    );
    assert_eq!(
        VerifiedResourceBundle::inspect(&resources, target).err(),
        Some(ResourceBundleStatus::FailedVerification)
    );
    let owned = connect_owned_remote_with_resources::<Operation, u32>(
        config,
        fixture.config.intent.clone(),
        resources,
    )
    .await
    .unwrap();
    assert_eq!(owned.catalog().repositories().len(), 1);
    assert_eq!(owned.catalog().resource_bundle_status(), ResourceBundleStatus::FailedVerification);
    owned.shutdown().await.unwrap();
    fixture.marker("stopped").await;
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn complete_shutdown_joins_remote_cleanup_before_releasing_the_owner() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "normal").unwrap();
    let owned =
        connect_owned_remote::<Operation, u32>(config(&fixture), fixture.config.intent.clone())
            .await
            .unwrap();
    let local =
        PathBuf::from(fs::read_to_string(fixture.root.path().join("local-socket")).unwrap());
    owned.shutdown_complete().await.unwrap();
    assert!(fixture.root.path().join("stopped").exists());
    assert!(!fixture.runtime().exists());
    assert!(!local.parent().unwrap().exists());
}

#[tokio::test]
async fn remote_owner_exits_before_its_forwarding_tunnel_is_removed() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), OWNER_BEFORE_TUNNEL_MODE).unwrap();
    let owned =
        connect_owned_remote::<Operation, u32>(config(&fixture), fixture.config.intent.clone())
            .await
            .unwrap();
    let local =
        PathBuf::from(fs::read_to_string(fixture.root.path().join("local-socket")).unwrap());
    assert!(local.exists());
    owned.shutdown_complete().await.unwrap();
    assert!(fixture.root.path().join(OWNER_BEFORE_TUNNEL_MARKER).exists());
    assert!(!fixture.runtime().exists());
    assert!(!local.parent().unwrap().exists());
}

#[tokio::test]
async fn failed_authentication_stops_owner_before_removing_its_tunnel() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), AUTH_FAIL_OWNER_BEFORE_TUNNEL_MODE).unwrap();
    let result =
        connect_owned_remote::<Operation, u32>(config(&fixture), fixture.config.intent.clone())
            .await;
    assert!(matches!(
        result.map_err(shared_errors::RemoteConnectError::into_undiagnosed),
        Err(shared_errors::RemoteConnectError::Protocol(_))
    ));
    fixture.marker(OWNER_BEFORE_TUNNEL_MARKER).await;
    assert!(!fixture.runtime().exists());
    let local =
        PathBuf::from(fs::read_to_string(fixture.root.path().join("local-socket")).unwrap());
    assert!(!local.parent().unwrap().exists());
}
#[tokio::test]
async fn authentication_version_and_catalog_failures_never_handoff_and_cleanup_owned_resources() {
    let mut results = Vec::new();
    for mode in ["authfail", "versionbad", "labelbad"] {
        let fixture = bootstrap::Fixture::new("normal", HELPER);
        fs::write(fixture.root.path().join("test-mode"), mode).unwrap();
        let result =
            connect_owned_remote::<Operation, u32>(config(&fixture), fixture.config.intent.clone())
                .await;
        let error = match result {
            Ok(_) => panic!("invalid peer cannot handoff"),
            Err(error) => error.into_undiagnosed(),
        };
        match mode {
            "authfail" => assert!(matches!(error, shared_errors::RemoteConnectError::Protocol(_))),
            "versionbad" => {
                assert!(matches!(error, shared_errors::RemoteConnectError::VersionMismatch))
            }
            "labelbad" => {
                assert!(matches!(error, shared_errors::RemoteConnectError::InvalidCatalog))
            }
            _ => panic!("unknown fixture"),
        }
        fixture.marker("stopped").await;
        assert!(!fixture.runtime().exists());
        assert!(fixture.stages().is_empty());
        results.push(mode);
    }
    assert_eq!(results.len(), 3);
}
fn other_target_artifact(
    fixture: &bootstrap::Fixture,
    host: DaemonArtifactTarget,
) -> Arc<VerifiedDaemonArtifact> {
    let other = [
        DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
    ]
    .into_iter()
    .find(|target| *target != host)
    .unwrap();
    let source = fixture.root.path().join("bundle");
    let directory = fixture.root.path().join(OTHER_TARGET_BUNDLE);
    fs::create_dir(&directory).unwrap();
    fs::copy(source.join("gitvane-daemon"), directory.join("gitvane-daemon")).unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    manifest["target"] = serde_json::to_value(other).unwrap();
    fs::write(directory.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    Arc::new(verify_daemon_artifact_bundle(&directory, other, env!("CARGO_PKG_VERSION")).unwrap())
}
#[tokio::test]
async fn host_whose_artifact_was_rejected_is_incompatible_and_stages_nothing() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "normal").unwrap();
    let mut config = config(&fixture);
    let host = config.artifacts[0].manifest().target();
    config.artifacts = vec![other_target_artifact(&fixture, host)];
    config.rejected_artifacts = vec![RejectedDaemonArtifact::new(
        host,
        Some(DaemonArtifactProtocolMismatch {
            found: STALE_PROTOCOL_VERSION,
            expected: REMOTE_PROTOCOL_VERSION,
        }),
    )];
    let result =
        connect_owned_remote::<Operation, u32>(config, fixture.config.intent.clone()).await;
    assert!(matches!(
        result,
        Err(shared_errors::RemoteConnectError::Protocol(
            Error::RemoteDaemonArtifactIncompatible { target, .. }
        )) if target == host.as_str()
    ));
    assert!(fixture.stages().is_empty());
}
#[tokio::test]
async fn same_label_grant_for_a_different_repository_path_is_rejected() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "pathbad").unwrap();
    let result =
        connect_owned_remote::<Operation, u32>(config(&fixture), fixture.config.intent.clone())
            .await;
    assert!(matches!(
        result.map_err(shared_errors::RemoteConnectError::into_undiagnosed),
        Err(shared_errors::RemoteConnectError::InvalidCatalog)
    ));
    fixture.marker("stopped").await;
    assert!(!fixture.runtime().exists());
    assert!(fixture.stages().is_empty());
}
#[tokio::test]
async fn cancellation_while_actual_catalog_is_held_keeps_cleanup_owned() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "heldcatalog").unwrap();
    let task = tokio::spawn(connect_owned_remote::<Operation, u32>(
        config(&fixture),
        fixture.config.intent.clone(),
    ));
    fixture.marker("catalog-waiting").await;
    assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 3);
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    fs::write(fixture.root.path().join("release"), b"release").unwrap();
    fixture.marker(CATALOG_HELD).await;
    assert_eq!(fs::read_to_string(fixture.root.path().join(CATALOG_HELD)).unwrap(), GRANT);
    fixture.marker("stopped").await;
    assert!(!fixture.runtime().exists());
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn dropping_authenticated_owner_keeps_joined_background_cleanup() {
    let fixture = bootstrap::Fixture::new("normal", HELPER);
    fs::write(fixture.root.path().join("test-mode"), "normal").unwrap();
    let owned =
        connect_owned_remote::<Operation, u32>(config(&fixture), fixture.config.intent.clone())
            .await
            .unwrap();
    assert_eq!(owned.catalog().repositories().len(), 1);
    assert_eq!(fs::read_dir(fixture.runtime()).unwrap().count(), 3);
    let local =
        PathBuf::from(fs::read_to_string(fixture.root.path().join("local-socket")).unwrap());
    drop(owned);
    fixture.marker("stopped").await;
    assert!(!fixture.runtime().exists());
    assert!(!local.parent().unwrap().exists());
    assert!(fixture.stages().is_empty());
}

#[tokio::test]
async fn launch_timeout_fills_phase_host_elapsed_budget_and_emits_phase_events() {
    let capture = trace_capture::TraceCapture::default();
    let _second_dispatcher_keeps_callsite_interest_per_dispatcher =
        tracing::dispatcher::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _subscriber = tracing::subscriber::set_default(capture.clone());
    let invalid_ready = bootstrap::Fixture::new("normal", HELPER);
    fs::write(invalid_ready.root.path().join("test-mode"), INVALID_READY_MODE).unwrap();
    fs::write(invalid_ready.root.path().join("shim-startup-ready"), DAEMON_READY_LINE).unwrap();
    let host = invalid_ready.config.intent.host().to_owned();
    let result = connect_owned_remote::<Operation, u32>(
        config(&invalid_ready),
        invalid_ready.config.intent.clone(),
    )
    .await;
    let error = match result {
        Err(error) => error,
        Ok(owned) => {
            owned.shutdown_complete().await.unwrap();
            panic!("daemon with invalid readiness connected");
        }
    };
    assert!(error.is_timeout());
    let failure = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
    assert_eq!(
        failure.phase(),
        Some(shared_types::remote_connect::RemoteConnectFailurePhase::Launch)
    );
    assert_eq!(failure.host(), Some(host.as_str()));
    let elapsed = failure.elapsed_ms().unwrap();
    let budget = failure.budget_ms().unwrap();
    assert!(elapsed > 0 && elapsed <= budget + WAIT.as_millis() as u64);
    assert_eq!(budget, READY_BUDGET_MS);

    let events = capture.events();
    let for_phase = |phase: &str, message: &str| {
        events
            .iter()
            .filter(|event| {
                event.fields.get("phase").map(String::as_str) == Some(phase)
                    && event.fields.get("message").map(String::as_str) == Some(message)
                    && event.fields.get("host").map(String::as_str) == Some(host.as_str())
            })
            .count()
    };
    for phase in ["Capability", "Upload", "Preparation"] {
        assert!(for_phase(phase, "remote connect phase started") >= 1, "{phase} start");
    }
    for phase in ["Capability", "Upload"] {
        assert!(for_phase(phase, "remote connect phase finished") >= 1, "{phase} end");
    }
    assert_eq!(for_phase("Launch", "remote connect phase timed out"), 1);
    assert_eq!(for_phase("Preparation", "remote connect phase timed out"), 0);
    let timed_out = events
        .iter()
        .filter(|event| {
            event.fields.get("message").map(String::as_str)
                == Some("remote connect phase timed out")
        })
        .collect::<Vec<_>>();
    assert_eq!(timed_out.len(), 1);
    assert_eq!(timed_out[0].level, tracing::Level::WARN);
    assert!(timed_out[0].fields.contains_key("elapsed_ms"));
    assert!(timed_out[0].fields.contains_key("budget_ms"));
    assert!(timed_out[0].fields.contains_key("code"));
    assert!(events.iter().all(|event| {
        event.fields.keys().all(|key| !matches!(key.as_str(), "secret" | "token" | "key"))
    }));
}
