mod common;

use common::assert_failure;
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RpcRequest, ServerWelcome,
};
use shared_types::{JobCancellationPoint, JobCancellationReason, JobPhase, JobProgress};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use tokio::net::UnixListener;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const TOKEN: [u8; 32] = [83; 32];
const GRANT: &str = "job-integration-grant";
const HOST_GRANT: &str = "job-integration-host-grant";
const INSTANCE: &str = "job-integration-instance";
const LABEL: &str = "job integration";
const QUERY_KEY: &str = "job-integration-key";
const MISSING_KEY: &str = "missing-job-key";
const SEQUENCE: u32 = 1;
const COMPLETED: u32 = 4;
const TOTAL: u32 = 10;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;

struct JobHost {
    repository: PathBuf,
}

impl ReadHandler for JobHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        let repository_path = self
            .repository
            .to_str()
            .ok_or_else(|| Error::RepositoryPathUnavailable { path: self.repository.clone() })?;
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
                repository_path: repository_path.to_owned(),
            }],
        }))
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        if request.grant_id.as_str() != GRANT {
            return Err(Error::Validation { reason: "unknown grant".to_owned() });
        }
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> Result<Self::Output> {
        let (job, phase, cancellation) = match request.params {
            RepositoryOperation::JobProgress(job) => (job, JobPhase::Running, false),
            RepositoryOperation::JobCancel(request) => (
                request.job,
                JobPhase::Cancelled {
                    reason: request.reason,
                    point: JobCancellationPoint::ReadCheckpoint,
                },
                true,
            ),
            _ => return Err(Error::Validation { reason: "unexpected operation".to_owned() }),
        };
        if job.query_key != QUERY_KEY || job.sequence != SEQUENCE {
            return Err(Error::JobNotFound { query_key: job.query_key, sequence: job.sequence });
        }
        if cancellation
            && !matches!(
                &phase,
                JobPhase::Cancelled { reason: JobCancellationReason::RequestedByUser, .. }
            )
        {
            return Err(Error::Validation { reason: "unexpected cancellation reason".to_owned() });
        }
        let progress =
            JobProgress { job, phase, completed_units: COMPLETED, total_units: Some(TOTAL) };
        Ok(if cancellation {
            RepositoryResult::JobCancel(progress)
        } else {
            RepositoryResult::JobProgress(progress)
        })
    }
}

fn command(runtime: &Path, operation: &str, query_key: &str, json: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--remote").arg(runtime).arg("--grant").arg(LABEL);
    if json {
        command.arg("--json");
    }
    command.args(["job", operation, query_key, "1"]).output().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_job_progress_and_cancel_use_the_daemon_route_and_typed_replies() {
    let fixture = common::repository();
    let runtime = fixture.temp.path().join("daemon-runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    std::fs::write(runtime.join("token"), TOKEN).unwrap();
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let server = Arc::new(
        RemoteServer::new(
            JobHost { repository: fixture.path.clone() },
            AuthSecret::from_bytes(TOKEN),
            RemoteIncarnationId::try_from(INSTANCE.to_owned()).unwrap(),
            ProtocolText::try_from("fixture-version".to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });

    for operation in ["progress", "cancel"] {
        let runtime_path = runtime.clone();
        let output =
            tokio::task::spawn_blocking(move || command(&runtime_path, operation, QUERY_KEY, true))
                .await
                .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        assert!(output.stderr.is_empty());
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["status"], "success");
        assert_eq!(reply["command"], format!("job.{operation}"));
        assert_eq!(reply["result"]["job"]["queryKey"], QUERY_KEY);
        if operation == "cancel" {
            assert_eq!(reply["result"]["phase"]["reason"], "requestedByUser");
        } else {
            assert_eq!(reply["result"]["phase"]["kind"], "running");
        }

        let runtime_path = runtime.clone();
        let human = tokio::task::spawn_blocking(move || {
            command(&runtime_path, operation, QUERY_KEY, false)
        })
        .await
        .unwrap();
        assert!(human.status.success());
        assert!(human.stderr.is_empty());
        let text = String::from_utf8(human.stdout).unwrap();
        assert!(text.contains("4/10"));

        let runtime_path = runtime.clone();
        let missing = tokio::task::spawn_blocking(move || {
            command(&runtime_path, operation, MISSING_KEY, true)
        })
        .await
        .unwrap();
        assert_eq!(missing.status.code(), Some(3));
        assert!(missing.stderr.is_empty());
        let reply: Value = serde_json::from_slice(&missing.stdout).unwrap();
        assert_failure(&reply, "job_not_found", "not_found");
    }
    serving.abort();
}
