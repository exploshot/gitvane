#![cfg(unix)]
mod config;
mod prepare_bootstrap;

use daemon_binding::DaemonReadBinding;
use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
use shared_errors::{Error, Result};
use shared_types::daemon_probe::{
    DaemonProbeIdentity, DAEMON_PROBE_PRODUCT, DAEMON_PROBE_SCHEMA_VERSION, MAX_DAEMON_PROBE_BYTES,
};
use shared_types::remote_protocol::{ProtocolText, RemoteIncarnationId, REMOTE_PROTOCOL_VERSION};
use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::net::UnixListener;
use tokio::signal::unix::{signal, SignalKind};
use tokio::task::JoinSet;
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::{
    repository_identity_from_directory, GrantSource, RepositoryScope,
};

const PREPARE_ARGUMENT: &str = "--prepare-bootstrap";
const BOOTSTRAP_FAILED: &str = "GitVane daemon refused bootstrap preparation";
const PROBE_ARGUMENT: &str = "--probe";
const VERSION_ARGUMENT: &str = "--version";
const MAX_AGENT_WORKERS: usize = 4;
const MAX_CONNECTIONS: usize = 32;
const SOCKET_MODE: u32 = 0o600;
const READY: &str = "GitVane daemon ready";
const FAILED: &str = "GitVane daemon refused startup or shutdown";
const INVALID: &str = "daemon configuration or lifecycle is invalid";
const ID_BYTES: usize = 16;
const HEX: &[u8; 16] = b"0123456789abcdef";

fn main() {
    if std::env::args_os().nth(1).is_some_and(|argument| argument == PREPARE_ARGUMENT) {
        if let Err(error) = run_preparation() {
            eprintln!("{BOOTSTRAP_FAILED}: {error}");
            std::process::exit(1);
        }
        return;
    }
    if run().is_err() {
        eprintln!("{FAILED}");
        std::process::exit(1);
    }
}
fn run_preparation() -> std::result::Result<(), shared_errors::DaemonBootstrapError> {
    if std::env::args_os().nth(2).is_some() {
        return Err(shared_errors::DaemonBootstrapError::InvalidMessage);
    }
    prepare_bootstrap::run()
}
fn run() -> Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let argument = arguments.next().ok_or_else(invalid)?;
    if arguments.next().is_some() {
        return Err(invalid());
    }
    if argument == PROBE_ARGUMENT {
        return write_probe();
    }
    if argument == VERSION_ARGUMENT {
        return write_version();
    }
    serve(PathBuf::from(argument))
}
fn write_version() -> Result<()> {
    writeln!(std::io::stdout().lock(), "{}", env!("CARGO_PKG_VERSION")).map_err(|_| invalid())
}
fn write_probe() -> Result<()> {
    let identity = DaemonProbeIdentity {
        schema_version: DAEMON_PROBE_SCHEMA_VERSION,
        product: DAEMON_PROBE_PRODUCT.to_owned(),
        binary_version: env!("CARGO_PKG_VERSION").to_owned(),
        protocol_version: REMOTE_PROTOCOL_VERSION,
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
    };
    if !identity.is_valid() {
        return Err(invalid());
    }
    let mut encoded = serde_json::to_vec(&identity).map_err(|_| invalid())?;
    encoded.push(b'\n');
    if encoded.len() > MAX_DAEMON_PROBE_BYTES {
        return Err(invalid());
    }
    std::io::stdout().lock().write_all(&encoded).map_err(|_| invalid())
}
#[tokio::main]
async fn serve(path: PathBuf) -> Result<()> {
    let config = config::load(&path)?;
    let scope = Arc::new(RepositoryScope::default());
    let mut repositories = Vec::new();
    let mut unique = BTreeSet::new();
    for repository in &config.repositories {
        let label = ProtocolText::try_from(repository.label.clone())?;
        if !repository.path.is_absolute() {
            return Err(invalid());
        }
        let canonical = std::fs::canonicalize(&repository.path).map_err(|_| invalid())?;
        if !unique.insert(canonical.clone()) {
            return Err(invalid());
        }
        scope.grant_repository_identity(
            repository_identity_from_directory(&canonical)?,
            &canonical,
            GrantSource::HostConfiguration,
        )?;
        repositories.push((label, Arc::new(scope.admit(&canonical)?)));
    }
    let scheduler = GitScheduler::default();
    let graph_cache = Arc::new(GraphCacheService::new(Arc::new(store::open_in_memory()?))?);
    let services = ReadServices {
        graph_cache: Some(Arc::clone(&graph_cache)),
        graph_pages: Some(Arc::new(Mutex::new(git_engine::GraphPageStore::new(
            git_engine::GraphPageLimits::default(),
        )?))),
    };
    let leases = Arc::new(
        agents::LeaseService::new(MAX_AGENT_WORKERS, Arc::new(agents::SystemLeaseClock::default()))
            .map_err(|_| invalid())?,
    );
    let binding = DaemonReadBinding::with_repositories_and_watches(
        scope,
        scheduler,
        services,
        leases,
        repositories,
    )?;
    let server = Arc::new(RemoteServer::new(
        binding.clone(),
        AuthSecret::from_bytes(config.token),
        incarnation()?,
        ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned())?,
        TransportLimits::default(),
    )?);
    let mut terminate = signal(SignalKind::terminate()).map_err(|_| invalid())?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| invalid())?;
    let socket = config.path.join(config::SOCKET_NAME);
    let listener = UnixListener::bind(&socket).map_err(|_| invalid())?;
    let metadata = std::fs::symlink_metadata(&socket).map_err(|_| invalid())?;
    let prepared = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(SOCKET_MODE))
        .map_err(|_| invalid())
        .and_then(|()| config::verify_directory(&config));
    if let Err(error) = prepared {
        drop(listener);
        remove_socket(&socket, &metadata)?;
        return Err(error);
    }
    println!("{READY}");
    let mut connections = JoinSet::new();
    let outcome = loop {
        tokio::select! {
            _ = terminate.recv() => break Ok(()),
            _ = interrupt.recv() => break Ok(()),
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        if connections.len() < MAX_CONNECTIONS {
                            let server = Arc::clone(&server);
                            connections.spawn(async move { server.serve_private_stream(stream).await });
                        }
                    },
                    Err(_) => break Err(invalid()),
                }
            },
            completed = connections.join_next(), if !connections.is_empty() => {
                if completed.is_some_and(|result| result.is_err()) { break Err(invalid()); }
            },
        }
    };
    drop(listener);
    let drained = binding.shutdown_and_drain().await;
    let cache_drained = graph_cache.shutdown();
    connections.abort_all();
    while connections.join_next().await.is_some() {}
    remove_socket(&socket, &metadata)?;
    drained?;
    cache_drained?;
    outcome
}
fn remove_socket(socket: &std::path::Path, metadata: &std::fs::Metadata) -> Result<()> {
    let current = std::fs::symlink_metadata(socket).map_err(|_| invalid())?;
    if current.dev() != metadata.dev() || current.ino() != metadata.ino() {
        return Err(invalid());
    }
    std::fs::remove_file(socket).map_err(|_| invalid())
}
fn incarnation() -> Result<RemoteIncarnationId> {
    let mut bytes = [0; ID_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| invalid())?;
    let mut text = String::with_capacity(ID_BYTES * 2);
    for byte in bytes {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 15) as usize] as char);
    }
    RemoteIncarnationId::try_from(text)
}
fn invalid() -> Error {
    Error::Validation { reason: INVALID.to_owned() }
}
