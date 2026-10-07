#![cfg(unix)]

use crate::common;

use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_protocol::{
    JsonRpcVersion, MAX_CHUNKED_REQUEST_WIRE_BYTES, MAX_REQUEST_BYTES, ProtocolText,
    REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId,
    RpcOperation, RpcRequest, ServerWelcome,
};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const GRANT: &str = "fixture-repository-grant";
const HOST_GRANT: &str = "fixture-host-grant";
const LABEL: &str = "Fixture";
const INCARNATION: &str = "fixture-incarnation";
const TOKEN_BYTES: usize = 32;
const TOKEN: [u8; TOKEN_BYTES] = [b'G'; TOKEN_BYTES];
const SOCKET: &str = "gitvane.sock";
const SOCKET_MODE: u32 = 0o600;
const TOKEN_FILE: &str = "token";
const TRACKED: &str = "tracked.txt";
const ENVELOPE_SESSION_BYTES: usize = 64;
const MUTATION_CASE_COUNT: usize = 3;
const OVERSIZED_CASE_COUNT: usize = 1;
const MERGED_BYTE: u8 = b'x';

struct Handler {
    repository: String,
    executed: Arc<AtomicUsize>,
}

impl ReadHandler for Handler {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(HOST_GRANT.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(GRANT.to_owned())?,
                label: ProtocolText::try_from(LABEL.to_owned())?,
                repository_path: self.repository.clone(),
            }],
        }))
    }

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        _: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> Result<Self::Output> {
        self.executed.fetch_add(1, Ordering::SeqCst);
        Err(Error::RemoteTransport { reason: "oversized request reached the daemon" })
    }
}

fn encoded_mutation_bytes(operation: MutationOperation) -> usize {
    let params = RepositoryOperation::Mutation(operation);
    let request = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("a".repeat(ENVELOPE_SESSION_BYTES)).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION.to_owned()).unwrap(),
        id: RequestId::new(u64::MAX).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT.to_owned()).unwrap(),
        method: params.method(),
        params,
    };
    serde_json::to_vec(&request).unwrap().len()
}

#[tokio::test]
async fn daemon_target_sends_chunkable_mutations_and_rejects_oversized_conflict_before_send() {
    let fixture = common::repository();
    let runtime = fixture.temp.path().join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::write(runtime.join(TOKEN_FILE), TOKEN).unwrap();
    let listener = tokio::net::UnixListener::bind(runtime.join(SOCKET)).unwrap();
    std::fs::set_permissions(runtime.join(SOCKET), std::fs::Permissions::from_mode(SOCKET_MODE))
        .unwrap();
    let executed = Arc::new(AtomicUsize::new(0));
    let server = RemoteServer::new(
        Handler {
            repository: fixture.path.to_str().unwrap().to_owned(),
            executed: Arc::clone(&executed),
        },
        AuthSecret::from_bytes(TOKEN),
        RemoteIncarnationId::try_from(INCARNATION.to_owned()).unwrap(),
        ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned()).unwrap(),
        TransportLimits::default(),
    )
    .unwrap();
    let served = tokio::spawn(async move {
        for _ in 0..MUTATION_CASE_COUNT + OVERSIZED_CASE_COUNT {
            let (stream, _) = listener.accept().await.unwrap();
            server.serve_private_stream(stream).await.unwrap();
        }
    });

    let version =
        json!({"scope": "fixture", "identity": "fixture", "blobOid": "fixture", "mode": 0});
    let save = json!({
        "path": TRACKED,
        "content": "x".repeat(MAX_REQUEST_BYTES + 1),
        "version": version,
    })
    .to_string();
    let empty_patch = MutationOperation::ApplyPatch {
        request: shared_types::PatchApplyRequest { patch_text: String::new() },
    };
    let patch_bytes = MAX_REQUEST_BYTES + 1 - encoded_mutation_bytes(empty_patch);
    let patch = "x".repeat(patch_bytes);
    assert_eq!(
        encoded_mutation_bytes(MutationOperation::ApplyPatch {
            request: shared_types::PatchApplyRequest { patch_text: patch.clone() },
        }),
        MAX_REQUEST_BYTES + 1
    );
    let conflicts = json!([{
        "path": TRACKED,
        "choice": {"kind": "merged", "content": vec![MERGED_BYTE; MAX_REQUEST_BYTES + 1]},
    }])
    .to_string();
    let cases = [
        ("save", save, vec!["git", "file", "save"]),
        ("patch", patch, vec!["git", "patch", "apply"]),
        ("conflicts", conflicts, vec!["git", "conflicts", "resolve-plan"]),
    ];
    assert_eq!(cases.len(), MUTATION_CASE_COUNT);
    for (name, input, command) in cases {
        if name == "patch" {
            assert_eq!(input.len(), patch_bytes);
        } else {
            assert!(input.len() > MAX_REQUEST_BYTES, "{name}");
        }
        let input_file = fixture.temp.path().join(format!("{name}.input"));
        std::fs::write(&input_file, input).unwrap();
        let runtime = runtime.clone();
        let output = tokio::task::spawn_blocking(move || {
            let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_gv"));
            process.args(["--remote", runtime.to_str().unwrap(), "--grant", LABEL, "--json"]);
            process.args(command);
            process.args(["--input-file", input_file.to_str().unwrap()]);
            if name != "save" {
                process.arg("--yes");
            }
            process.output().unwrap()
        })
        .await
        .unwrap();
        assert_eq!(
            output.status.code(),
            Some(8),
            "{name}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["class"], "transport", "{name}: {reply}");
    }
    assert_eq!(executed.load(Ordering::SeqCst), MUTATION_CASE_COUNT);
    let encoded_merged_byte = serde_json::to_string(&MERGED_BYTE).unwrap().len() + 1;
    let oversized_merged_bytes = MAX_CHUNKED_REQUEST_WIRE_BYTES / encoded_merged_byte + 1;
    let oversized_conflicts = json!([{
        "path": TRACKED,
        "choice": {"kind": "merged", "content": vec![MERGED_BYTE; oversized_merged_bytes]},
    }])
    .to_string();
    assert!(oversized_conflicts.len() > MAX_CHUNKED_REQUEST_WIRE_BYTES);
    let input_file = fixture.temp.path().join("oversized-conflicts.input");
    std::fs::write(&input_file, oversized_conflicts).unwrap();
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(["--remote", runtime.to_str().unwrap(), "--grant", LABEL, "--json"])
            .args(["git", "conflicts", "resolve-plan", "--input-file"])
            .arg(input_file)
            .arg("--yes")
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(output.status.code(), Some(2), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
    assert_eq!(
        reply["message"],
        "validation rejected input: remote request exceeds the negotiated transfer limit"
    );
    served.await.unwrap();
    assert_eq!(executed.load(Ordering::SeqCst), MUTATION_CASE_COUNT);
}
