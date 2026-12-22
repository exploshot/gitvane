use crate::common;
use agents::{LeaseService, SystemLeaseClock};
use daemon_binding::DaemonReadBinding;
use providers_remote::{AuthSecret, RemoteClient, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteIncarnationId,
    RpcResponse,
};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;
use tokio::net::UnixListener;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadServices};
use workspace_runtime::repository_operation::{
    RepositoryOperation, RepositoryResult, remote_job_id,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const TOKEN: [u8; 32] = [83; 32];
const INSTANCE: &str = "job-integration-instance";
const LABEL: &str = "job integration";
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const LEASE_CAPACITY: usize = 1;

fn local_command(
    runtime: &Path,
    repository: &Path,
    operation: &str,
    query_key: &str,
    json: bool,
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repository);
    command.env("GITVANE_DAEMON_RUNTIME_DIR", runtime);
    if json {
        command.arg("--json");
    }
    command.args(["job", operation, query_key, "1"]).output().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn another_gv_process_resolves_a_real_daemon_job_after_its_session_closes() {
    let fixture = common::repository();
    let runtime = fixture.temp.path().join("real-job-runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    std::fs::write(runtime.join("token"), TOKEN).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.path).unwrap(),
            &fixture.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&fixture.path).unwrap());
    let binding = DaemonReadBinding::with_repositories(
        scope,
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock)).unwrap()),
        fixture.temp.path().join("data"),
        vec![(ProtocolText::try_from(LABEL.to_owned()).unwrap(), admission)],
    )
    .unwrap();
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(TOKEN),
            RemoteIncarnationId::try_from(INSTANCE.to_owned()).unwrap(),
            ProtocolText::try_from("fixture-version".to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });
    let stream = tokio::net::UnixStream::connect(runtime.join("gitvane.sock")).await.unwrap();
    let client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        stream,
        &AuthSecret::from_bytes(TOKEN),
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: HandshakeNonce::try_from("job-fixture-nonce-0001".to_owned()).unwrap(),
            client_version: ProtocolText::try_from("fixture-version".to_owned()).unwrap(),
        },
        TransportLimits::default(),
    )
    .await
    .unwrap();
    let session = client.welcome().session_id.clone();
    let grant = client.repository_grants().repositories[0].grant_id.clone();
    let response =
        client.request(grant, RepositoryOperation::Read(ReadOperation::Branches {})).await.unwrap();
    let request_id = match response {
        RpcResponse::Success(success) => success.id,
        RpcResponse::Failure(failure) => panic!("read failed: {failure:?}"),
    };
    client.shutdown().await.unwrap();
    let query_key = remote_job_id(&session, &request_id.value().to_string()).query_key;
    for operation in ["progress", "cancel"] {
        let runtime_path = runtime.clone();
        let repository = fixture.path.clone();
        let command_query_key = query_key.clone();
        let output = tokio::task::spawn_blocking(move || {
            local_command(&runtime_path, &repository, operation, &command_query_key, true)
        })
        .await
        .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["result"]["job"]["queryKey"], query_key);
        assert_eq!(reply["result"]["phase"]["kind"], "succeeded");
    }
    serving.abort();
}
