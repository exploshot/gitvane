use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RpcRequest, ServerWelcome,
};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UnixListener;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const GRANT: &str = "scripted-fixture";
const GRANT_ID: &str = "scripted-fixture-grant";
const HOST_GRANT_ID: &str = "scripted-fixture-host";
const INSTANCE: &str = "scripted-fixture-instance";
const SECRET: [u8; 32] = [71; 32];
const PRIVATE_RUNTIME_MODE: u32 = 0o700;
const TIMEOUT: Duration = Duration::from_secs(5);

struct ScriptedHost {
    operations: Arc<Mutex<Vec<RepositoryOperation>>>,
    result: RepositoryResult,
}

impl ReadHandler for ScriptedHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> shared_errors::Result<()> {
        Ok(())
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> shared_errors::Result<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(HOST_GRANT_ID.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned())?,
                label: ProtocolText::try_from(GRANT.to_owned())?,
                repository_path: "/remote/only/repository".to_owned(),
            }],
        }))
    }

    fn resolve_grant(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> shared_errors::Result<RemoteGrantId> {
        assert_eq!(request.grant_id.as_str(), GRANT_ID);
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, _: &RepositoryOperation, _: &RepositoryResult) -> bool {
        true
    }

    async fn execute(
        &self,
        request: RpcRequest<RepositoryOperation>,
        _: Cancellation,
    ) -> shared_errors::Result<RepositoryResult> {
        self.operations.lock().expect("operations").push(request.params);
        Ok(self.result.clone())
    }
}

pub async fn invoke_scripted_remote(
    data_dir: &Path,
    arguments: &[&str],
    result: RepositoryResult,
) -> (Output, Vec<RepositoryOperation>) {
    let runtime = tempfile::tempdir().expect("runtime");
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.path().join("token"), SECRET).expect("fixture secret");
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).expect("socket");
    let operations = Arc::new(Mutex::new(Vec::new()));
    let server = RemoteServer::new(
        ScriptedHost { operations: Arc::clone(&operations), result },
        AuthSecret::from_bytes(SECRET),
        RemoteIncarnationId::try_from(INSTANCE.to_owned()).expect("instance"),
        ProtocolText::try_from(INSTANCE.to_owned()).expect("version"),
        TransportLimits::default(),
    )
    .expect("server");
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("connection");
        server.serve_private_stream(stream).await.expect("serve scripted remote");
    });
    let runtime_path = runtime.path().to_owned();
    let data_dir = data_dir.to_owned();
    let arguments: Vec<String> = arguments.iter().map(|value| (*value).to_owned()).collect();
    let process = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .args(["--grant", GRANT, "--json"])
            .args(arguments)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
            .output()
            .expect("remote command")
    });
    let output = tokio::time::timeout(TIMEOUT, process)
        .await
        .expect("command timeout")
        .expect("process task");
    tokio::time::timeout(TIMEOUT, serving).await.expect("server timeout").expect("server task");
    let observed = operations.lock().expect("recorded operations").clone();
    (output, observed)
}
