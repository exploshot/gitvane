#![cfg(unix)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use ngg::remote_connections::RemoteConnections;
use providers_remote::{
    AuthSecret, Cancellation, ReadHandler, RemoteClient, RemoteServer, TransportLimits,
};
use shared_errors::{Error, Result};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_protocol::*;
use shared_types::{BranchRef, RefKind};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

#[derive(Default)]
struct Handler {
    effects: AtomicUsize,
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
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from("fixture-grant-one".to_owned())?,
                label: ProtocolText::try_from("Remote fixture".to_owned())?,
            }],
        }))
    }
    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        if request.grant_id.as_str() != "fixture-grant-one" {
            return Err(Error::RemoteTransport { reason: "unregistered fixture grant" });
        }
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
        self.effects.fetch_add(1, Ordering::SeqCst);
        Err(Error::RemoteTransport { reason: "fixture operation outcome cannot be confirmed" })
    }
}

#[derive(Clone, Default)]
struct ReadFixture(Arc<Handler>);
impl ReadHandler for ReadFixture {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;
    fn session_opened(&self, welcome: &ServerWelcome) -> Result<()> {
        self.0.session_opened(welcome)
    }
    fn session_closed(&self, session: &RemoteSessionId) {
        self.0.session_closed(session);
    }
    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        self.0.repository_grants(welcome)
    }
    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        self.0.resolve_grant(request)
    }
    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }
    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> Result<Self::Output> {
        if matches!(request.params, RepositoryOperation::Read(ReadOperation::Branches {})) {
            self.0.effects.fetch_add(1, Ordering::SeqCst);
            return Ok(RepositoryResult::Read(ReadResult::Branches(vec![BranchRef {
                name: "main".into(),
                full_name: "refs/heads/main".into(),
                kind: RefKind::LocalBranch,
                target_sha: "a".repeat(40),
                is_head: true,
                upstream: None,
                ahead: 0,
                behind: 0,
            }])));
        }
        self.0.execute(request, cancellation).await
    }
}

#[tokio::test]
async fn only_catalog_endpoints_route_and_unknown_mutation_outcomes_remain_typed() {
    let handler = ReadFixture::default();
    let server = RemoteServer::new(
        handler.clone(),
        AuthSecret::from_bytes([9; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        ProtocolText::try_from("fixture".to_owned()).unwrap(),
        TransportLimits::default(),
    )
    .unwrap();
    let (left, right) = tokio::net::UnixStream::pair().unwrap();
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        right,
        &AuthSecret::from_bytes([9; 32]),
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: HandshakeNonce::try_from("fixture-client-nonce".to_owned()).unwrap(),
            client_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
        },
        TransportLimits::default(),
    )
    .await
    .unwrap();
    let registry = RemoteConnections::default();
    let repositories = registry.register(client, |_| Ok(())).unwrap();
    assert_eq!(repositories.len(), 1);
    assert_eq!(repositories[0].label, "Remote fixture");
    let operation = RepositoryOperation::Read(ReadOperation::Branches {});
    for unknown in ["/local/repository", "remote://unknown/repository"] {
        assert!(registry.request(unknown, operation.clone()).await.is_err());
    }
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 0);
    let result = registry.request(&repositories[0].endpoint, operation).await.unwrap();
    let RpcResponse::Success(success) = result else { panic!("expected populated branch result") };
    let RepositoryResult::Read(ReadResult::Branches(branches)) = success.result else {
        panic!("wrong operation result")
    };
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].name, "main");
    let result = registry
        .request(
            &repositories[0].endpoint,
            RepositoryOperation::Mutation(MutationOperation::StageFile { path: "file.txt".into() }),
        )
        .await
        .unwrap();
    let RpcResponse::Failure(failure) = result else { panic!("mutation uncertainty was lost") };
    assert_eq!(failure.error.code, RpcFailureCode::OutcomeUnknown);
    assert_eq!(failure.grant_id.as_str(), "fixture-grant-one");
    assert!(failure.id.value() > success.id.value());
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 2);
    registry.shutdown().await.unwrap();
    assert!(registry
        .request(&repositories[0].endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await
        .is_err());
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 2);
    let _closed_transport = serving.await.unwrap();
}
