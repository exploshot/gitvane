use crate::commands::transport::TokenArgs;
use crate::reply::{result_mismatch, Failure};
use crate::GlobalArgs;
use agents::{LeaseService, SystemLeaseClock};
use providers::git_config_credentials::{CredentialOperationGuard, GitConfigCredentialSource};
use providers_remote::{AuthSecret, RemoteClient, TransportLimits};
use shared_errors::Error;
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, RemoteGrantId, RpcResponse, REMOTE_PROTOCOL_VERSION,
};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::net::UnixStream;
use workspace_runtime::{
    graph_cache::GraphCacheService,
    jobs::{GitScheduler, JobContext, MutationInterruption},
    lease_gate::LeaseMutationAdmission,
    mutations::{execute_guarded_mutation, MutationAdmission, MutationOperation, MutationResult},
    reads::{execute_read, ReadOperation, ReadResult, ReadServices},
    repository_operation::{RepositoryOperation, RepositoryResult},
    repository_scope::{
        repository_identity_from_directory, GrantSource, RepositoryAdmission, RepositoryScope,
    },
    stack_mutation::execute_guarded_stack_mutation,
    transport::{execute_guarded_transport, TransportOperation, TransportResult},
};

const LEASE_CAPACITY: usize = 1;
const SOCKET_NAME: &str = "gitvane.sock";
const TOKEN_NAME: &str = "token";
const TOKEN_BYTES: usize = 32;
const NONCE_BYTES: usize = 16;
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CURRENT_DIRECTORY_OPERATION: &str = "cli_current_directory";
const DAEMON_UNREACHABLE: &str = "gitvane-daemon runtime directory is unreachable";
const NONCE_OPERATION: &str = "cli_handshake_nonce";
const REPOSITORY_UNREADABLE: &str = "repository directory is not accessible";
const TOKEN_INVALID: &str = "daemon token must be exactly 32 bytes";
const GRANT_MISSING: &str = "the daemon grants no repository with this label";
const GRANT_AMBIGUOUS: &str = "the daemon grants several repositories with this label";
const LOCAL_ONLY: &str = "this command runs only against a local repository";
const MUTATION_COMMAND: &str = "mutation";
const READ_COMMAND: &str = "read";
const TRANSPORT_COMMAND: &str = "transport";
const TOKEN_REMOTE_UNSUPPORTED: &str = "token flags require a local gv process";
const TOKEN_REMOTE_MISSING: &str = "the selected remote is not configured";
const TOKEN_UPSTREAM_MISSING: &str = "token flags require a branch with a remote upstream";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const CREDENTIAL_REJECT_OPERATION: &str = "git_credential_reject";

type Client = RemoteClient<RepositoryOperation, RepositoryResult>;

pub enum Target {
    Local(Local),
    Remote(Box<Remote>),
}

pub struct Local {
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    services: ReadServices,
    path: PathBuf,
    gate: Arc<dyn MutationAdmission>,
    credential_source: Arc<GitConfigCredentialSource>,
    _credential_guard: CredentialOperationGuard,
}

pub struct Remote {
    client: Client,
    grant: RemoteGrantId,
}

pub struct TransportResponse {
    pub result: TransportResult,
    pub warning: Option<String>,
}

impl Target {
    pub async fn open(global: &GlobalArgs) -> Result<Self, Failure> {
        match (&global.remote, &global.grant) {
            (Some(runtime), Some(label)) => {
                Ok(Self::Remote(Box::new(Remote::open(runtime, label).await?)))
            }
            _ => Ok(Self::Local(Local::open(
                repository_directory(global)?,
                global.interactive_credentials,
            )?)),
        }
    }

    pub fn local(&self) -> Result<&Local, Failure> {
        match self {
            Self::Local(local) => Ok(local),
            Self::Remote(_) => Err(Error::Validation { reason: LOCAL_ONLY.to_owned() }.into()),
        }
    }

    pub async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Failure> {
        match self {
            Self::Local(local) => local.read(operation).await,
            Self::Remote(remote) => {
                match remote.request(RepositoryOperation::Read(operation)).await? {
                    RepositoryResult::Read(result) => Ok(result),
                    _ => Err(result_mismatch(READ_COMMAND)),
                }
            }
        }
    }

    pub async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult, Failure> {
        match self {
            Self::Local(local) => local.mutate(operation).await,
            Self::Remote(remote) => {
                match remote.request(RepositoryOperation::Mutation(operation)).await? {
                    RepositoryResult::Mutation(result) => Ok(result),
                    _ => Err(result_mismatch(MUTATION_COMMAND)),
                }
            }
        }
    }

    pub async fn transport(
        &self,
        operation: TransportOperation,
        token: &TokenArgs,
    ) -> Result<TransportResponse, Failure> {
        match self {
            Self::Local(local) => local.transport(operation, token).await,
            Self::Remote(remote) => {
                if token.selected() {
                    return Err(
                        Error::Validation { reason: TOKEN_REMOTE_UNSUPPORTED.to_owned() }.into()
                    );
                }
                match remote.request(RepositoryOperation::Transport(operation)).await? {
                    RepositoryResult::Transport(result) => {
                        Ok(TransportResponse { result, warning: None })
                    }
                    _ => Err(result_mismatch(TRANSPORT_COMMAND)),
                }
            }
        }
    }

    pub async fn close(self) -> Result<(), Failure> {
        match self {
            Self::Local(_) => Ok(()),
            Self::Remote(remote) => Ok(remote.client.shutdown().await?),
        }
    }
}

fn repository_directory(global: &GlobalArgs) -> Result<PathBuf, Failure> {
    match &global.repo {
        Some(path) => Ok(path.clone()),
        None => std::env::current_dir().map_err(|error| {
            Failure::Local(Error::Repo {
                operation: CURRENT_DIRECTORY_OPERATION,
                path: None,
                detail: error.to_string(),
            })
        }),
    }
}

impl Local {
    pub fn open(repository: PathBuf, interactive_credentials: bool) -> Result<Self, Failure> {
        let canonical = std::fs::canonicalize(&repository).map_err(|error| Error::Validation {
            reason: format!("{REPOSITORY_UNREADABLE}: {error}"),
        })?;
        let identity = repository_identity_from_directory(&canonical)?;
        let scope = Arc::new(RepositoryScope::default());
        scope.grant_repository_identity(identity, &canonical, GrantSource::HostConfiguration)?;
        let leases = LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        let gate = Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), Arc::new(leases)));
        let pages = git_engine::GraphPageStore::new(git_engine::GraphPageLimits::default())?;
        let graph_cache = GraphCacheService::new(Arc::new(store::open_in_memory()?))?;
        let services = ReadServices {
            graph_cache: Some(Arc::new(graph_cache)),
            graph_pages: Some(Arc::new(Mutex::new(pages))),
            history_index: None,
        };
        let credential_source = Arc::new(GitConfigCredentialSource::with_interaction(
            canonical.clone(),
            interactive_credentials,
        ));
        let credential_guard = credential_source.operation_guard();
        Ok(Self {
            scope,
            scheduler: GitScheduler::default(),
            services,
            path: canonical,
            gate,
            credential_source,
            _credential_guard: credential_guard,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn scope(&self) -> Arc<RepositoryScope> {
        Arc::clone(&self.scope)
    }

    pub fn admission(&self) -> Result<Arc<RepositoryAdmission>, Failure> {
        Ok(Arc::new(self.scope.admit(&self.path)?))
    }

    pub async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Failure> {
        Ok(execute_read(
            self.scope(),
            &self.scheduler,
            self.services.clone(),
            self.path.clone(),
            operation,
            None,
        )
        .await?)
    }

    pub async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult, Failure> {
        Ok(execute_guarded_mutation(
            self.scope(),
            &self.scheduler,
            self.path.clone(),
            operation,
            None,
            Arc::clone(&self.gate),
        )
        .await?)
    }

    pub async fn stack_mutation<T, F>(
        &self,
        interruption: MutationInterruption,
        operation: F,
    ) -> Result<T, Failure>
    where
        T: serde::Serialize + Send + 'static,
        F: FnOnce(PathBuf, JobContext) -> shared_errors::Result<T> + Send + 'static,
    {
        Ok(execute_guarded_stack_mutation(
            &self.scheduler,
            self.scope(),
            self.admission()?,
            Arc::clone(&self.gate),
            interruption,
            None,
            operation,
        )
        .await?)
    }

    pub async fn transport(
        &self,
        operation: TransportOperation,
        token: &TokenArgs,
    ) -> Result<TransportResponse, Failure> {
        if token.selected() {
            let credentials = self.credentials(&operation, token)?;
            let result = self.execute_transport(operation, credentials).await?;
            return Ok(TransportResponse { result, warning: None });
        }
        let source = Arc::clone(&self.credential_source);
        let result = self.execute_transport(operation, source.clone()).await;
        settle_transport_result(source, result).await
    }

    async fn execute_transport(
        &self,
        operation: TransportOperation,
        credentials: Arc<dyn git_engine::CredentialSource>,
    ) -> shared_errors::Result<TransportResult> {
        execute_guarded_transport(
            self.scope(),
            &self.scheduler,
            self.path.clone(),
            operation,
            credentials,
            None,
            Arc::clone(&self.gate),
        )
        .await
    }

    fn credentials(
        &self,
        operation: &TransportOperation,
        token: &TokenArgs,
    ) -> Result<Arc<dyn git_engine::CredentialSource>, Failure> {
        let path = self
            .path
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
        let (name, intent) = match operation {
            TransportOperation::Fetch { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Fetch)
            }
            TransportOperation::Pull { .. } => {
                (git_engine::pull_remote_name(path)?, git_engine::RemoteIntent::Fetch)
            }
            TransportOperation::Push { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
            TransportOperation::PushRefspec { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
            TransportOperation::DeleteRemoteBranch { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
        };
        let Some(name) = name else {
            return Err(Error::Validation { reason: TOKEN_UPSTREAM_MISSING.to_owned() }.into());
        };
        let remotes = match intent {
            git_engine::RemoteIntent::Fetch => git_engine::list_remotes(path)?
                .into_iter()
                .map(|remote| (remote.name, remote.sanitized_url))
                .collect::<Vec<_>>(),
            git_engine::RemoteIntent::Push => git_engine::list_remote_push_urls(path)?
                .into_iter()
                .map(|remote| (remote.name, remote.sanitized_url))
                .collect::<Vec<_>>(),
        };
        let url = remotes
            .into_iter()
            .find(|(remote_name, _)| *remote_name == name)
            .map(|(_, url)| url)
            .ok_or_else(|| Error::Validation { reason: TOKEN_REMOTE_MISSING.to_owned() })?;
        let remote = git_engine::RemoteIdentity::parse(&url)?;
        Ok(Arc::new(token.source(remote, intent)?))
    }
}

pub async fn settle_transport_result(
    source: Arc<GitConfigCredentialSource>,
    result: shared_errors::Result<TransportResult>,
) -> Result<TransportResponse, Failure> {
    match result {
        Ok(outcome) => Ok(TransportResponse { result: outcome, warning: source.take_warning() }),
        Err(error) => {
            if matches!(&error, Error::Authentication { .. }) {
                let rejected = Arc::clone(&source);
                let result = tokio::task::spawn_blocking(move || rejected.finish(false)).await;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(warning)) => source.record_warning(warning),
                    Err(warning) => source.record_warning(Error::Repo {
                        operation: CREDENTIAL_REJECT_OPERATION,
                        path: None,
                        detail: warning.to_string(),
                    }),
                }
            }
            match source.take_warning() {
                Some(warning) => Err(Failure::LocalWithWarning { error: Box::new(error), warning }),
                None => Err(error.into()),
            }
        }
    }
}

impl Remote {
    async fn open(runtime: &Path, label: &str) -> Result<Self, Failure> {
        let secret = AuthSecret::from_bytes(read_token(&runtime.join(TOKEN_NAME))?);
        let stream =
            UnixStream::connect(runtime.join(SOCKET_NAME)).await.map_err(|_| daemon_error())?;
        let client =
            Client::connect_private_stream(stream, &secret, hello()?, TransportLimits::default())
                .await?;
        let mut matches = client
            .repository_grants()
            .repositories
            .iter()
            .filter(|entry| entry.label.as_str() == label)
            .map(|entry| entry.grant_id.clone());
        let grant = match (matches.next(), matches.next()) {
            (Some(grant), None) => grant,
            (None, _) => return Err(Error::Validation { reason: GRANT_MISSING.to_owned() }.into()),
            (Some(_), Some(_)) => {
                return Err(Error::Validation { reason: GRANT_AMBIGUOUS.to_owned() }.into())
            }
        };
        Ok(Self { client, grant })
    }

    async fn request(&self, operation: RepositoryOperation) -> Result<RepositoryResult, Failure> {
        match self.client.request(self.grant.clone(), operation).await? {
            RpcResponse::Success(success) => Ok(success.result),
            RpcResponse::Failure(failure) => Err(Failure::from_rpc(failure)),
        }
    }
}

fn read_token(path: &Path) -> Result<[u8; TOKEN_BYTES], Failure> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .map_err(|_| daemon_error())?;
    <[u8; TOKEN_BYTES]>::try_from(bytes.as_slice())
        .map_err(|_| Failure::Local(Error::Validation { reason: TOKEN_INVALID.to_owned() }))
}

fn daemon_error() -> Failure {
    Failure::Local(Error::RemoteTransport { reason: DAEMON_UNREACHABLE })
}

fn hello() -> Result<ClientHello, Failure> {
    let mut bytes = [0; NONCE_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| {
        Failure::Local(Error::Repo {
            operation: NONCE_OPERATION,
            path: None,
            detail: error.to_string(),
        })
    })?;
    let nonce: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from(nonce)?,
        client_version: ProtocolText::try_from(CLIENT_VERSION.to_owned())?,
    })
}
