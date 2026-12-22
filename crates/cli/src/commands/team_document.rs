use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use git_engine::Converged;
use gitvane_core::team_document_endpoint::{bind_team_endpoint, skipped_entry_text};
use providers::team_document_iroh::{TeamDocumentEndpoint, TeamDocumentReplica};
use serde::Serialize;
use shared_errors::{Error, TeamDocumentRejection};
use std::net::SocketAddr;
use std::sync::Arc;
use team_docs::DeviceId;
use workspace_runtime::presence::PresenceHost;
use workspace_runtime::team_document_sync::{
    PeerDocumentReplica, TeamDocumentSyncRequest, peer_ref_name,
};

const CREATE_ABOUT: &str = "Create a signed team document bound to this repository";
const SYNC_ABOUT: &str = "Publish, push, fetch and merge a team document";
const DOCUMENT_HELP: &str = "Document identifier";
const CREATE_COMMAND: &str = "team-document.create";
const CREATE_COMPLETE: &str = "Created team document";
const SYNC_COMMAND: &str = "team-document.sync";
const SYNC_COMPLETE: &str = "Synced team document";
const SKIPPED_PREFIX: &str = "skipped team document refs: ";
const SKIPPED_SEPARATOR: &str = "; ";
const SERVE_COMMAND: &str = "team-document.serve";
const TAKE_OWNERSHIP_HELP: &str =
    "Take the document from another repository; reviews of both repositories are then shared";
const REFUSED_PREFIX: &str = "refused a peer request for ";
const REFUSED_HINT: &str = ": this repository does not hold it alone; sync it from here first, or pass \
     --take-ownership to gv team-document sync-peer to share both repositories' reviews";
const SYNC_PEER_COMMAND: &str = "team-document.sync-peer";
const ENDPOINT_PREFIX: &str = "iroh endpoint ";
const PEER_SYNCED_PREFIX: &str = "Synced team document over iroh with ";
const PEER_COUNT_SEPARATOR: &str = " of ";
const PEER_COUNT_SUFFIX: &str = " peer(s): ";
const DEFAULT_REMOTE: &str = "origin";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TeamDocumentCommand {
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(help = DOCUMENT_HELP, value_parser = crate::parse_text)]
        document: String,
    },
    #[command(about = SYNC_ABOUT)]
    Sync {
        #[arg(help = DOCUMENT_HELP, value_parser = crate::parse_text)]
        document: String,
        #[arg(
            long,
            default_value = DEFAULT_REMOTE,
            help = "Remote to sync with",
            value_parser = crate::parse_text
        )]
        on_remote: String,
        #[arg(long, help = TAKE_OWNERSHIP_HELP)]
        take_ownership: bool,
    },
    #[command(about = "Serve team documents to trusted iroh peers until interrupted")]
    Serve,
    #[command(about = "Sync a team document with trusted iroh peers")]
    SyncPeer {
        #[arg(help = "Document identifier", value_parser = crate::parse_text)]
        document: String,
        #[arg(long, help = "Trusted device id of one peer; every trusted peer when omitted", value_parser = crate::parse_text)]
        peer: Option<String>,
        #[arg(
            long,
            help = "Socket address of the peer, ip:port; remembered for later syncs",
            requires = "peer"
        )]
        address: Vec<SocketAddr>,
        #[arg(long, help = TAKE_OWNERSHIP_HELP)]
        take_ownership: bool,
    },
}

pub async fn run(command: TeamDocumentCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        TeamDocumentCommand::Create { document } => {
            let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
            let vault = gitvane_core::team_document_endpoint::local_key_vault();
            let admission = target.local()?.admission()?;
            let created = workspace_runtime::team_identity::create_graph_document(
                &store, &vault, &admission, &document,
            )?;
            let text = format!("{CREATE_COMPLETE} {document}: {}", created.id);
            Ok(Output::new(CREATE_COMMAND, &created, text)?)
        }
        TeamDocumentCommand::Sync { document, on_remote, take_ownership } => {
            let request =
                TeamDocumentSyncRequest { remote_name: on_remote, document, take_ownership };
            let (outcome, warning) = target.local()?.team_document_sync(request).await?;
            let text = format!(
                "{SYNC_COMPLETE} {} as peer {}: {} update(s) merged, {} record(s)",
                outcome.document,
                peer_ref_name(outcome.peer),
                outcome.merged_updates,
                outcome.records
            );
            let warning = skipped_warning(&outcome.skipped, warning);
            Ok(Output::new(SYNC_COMMAND, &outcome, text)?.with_warning(warning))
        }
        TeamDocumentCommand::Serve => {
            let (replica, presence, endpoint) = bind(target, false).await?;
            let (announcement, text) = announce(&endpoint);
            eprintln!("{text}");
            let ended = tokio::select! {
                served = endpoint.serve(Arc::new(replica), presence) => served,
                interrupt = tokio::signal::ctrl_c() => {
                    interrupt.map_err(|error| Error::Ipc { detail: error.to_string() })
                }
            };
            endpoint.close().await;
            ended?;
            Ok(Output::new(SERVE_COMMAND, &announcement, text)?)
        }
        TeamDocumentCommand::SyncPeer { document, peer, address, take_ownership } => {
            let (replica, _, endpoint) = bind(target, take_ownership).await?;
            let synced = async {
                let routes = peer_routes(&replica.0, peer.as_deref(), &address)?;
                Ok::<_, Error>(endpoint.sync_peers(&replica, &document, &routes).await)
            }
            .await;
            endpoint.close().await;
            let mut first_error = None;
            let peers = synced?
                .into_iter()
                .map(|outcome| {
                    let peer = outcome.peer.to_hex();
                    match outcome.result {
                        Ok(skipped) => PeerOutcome { peer, skipped, error: None },
                        Err(error) => {
                            let message = error.to_string();
                            first_error.get_or_insert(error);
                            PeerOutcome { peer, skipped: Vec::new(), error: Some(message) }
                        }
                    }
                })
                .collect::<Vec<_>>();
            let synced = peers.iter().filter(|outcome| outcome.error.is_none()).count();
            if synced == 0
                && let Some(error) = first_error
            {
                return Err(error.into());
            }
            let text = format!(
                "{PEER_SYNCED_PREFIX}{synced}{PEER_COUNT_SEPARATOR}{}{PEER_COUNT_SUFFIX}{document}",
                peers.len()
            );
            let skipped: Vec<_> =
                peers.iter().flat_map(|outcome| outcome.skipped.clone()).collect();
            let warning = skipped_warning(&skipped, None);
            let output =
                Output::new(SYNC_PEER_COMMAND, &PeerSynced { document, peers }, text.clone())?
                    .with_warning(warning);
            Ok(match first_error {
                Some(error) => output.with_partial_failure(Failure::PartialActions {
                    source: Box::new(Failure::from(error)),
                    actions: text,
                }),
                None => output,
            })
        }
    }
}

fn peer_routes(
    replica: &PeerDocumentReplica,
    peer: Option<&str>,
    addresses: &[SocketAddr],
) -> Result<Vec<(DeviceId, Vec<SocketAddr>)>, Error> {
    let Some(peer) = peer else {
        let routes = replica.peer_routes()?;
        if routes.is_empty() {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer });
        }
        return Ok(routes);
    };
    let id = DeviceId::from_hex(peer)?;
    let (device, mut known) = replica
        .peer_routes()?
        .into_iter()
        .find(|(device, _)| *device == id)
        .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer })?;
    for address in addresses {
        replica.remember_peer_address(&id, *address)?;
        if !known.contains(address) {
            known.push(*address);
        }
    }
    Ok(vec![(device, known)])
}

struct IrohReplica(Arc<PeerDocumentReplica>);

impl TeamDocumentReplica for IrohReplica {
    async fn converge(
        &self,
        document: String,
        requester: DeviceId,
        remote: Option<Vec<u8>>,
    ) -> Result<Converged, Error> {
        let serves_peer = remote.is_some();
        let answer = self.0.converge(document.clone(), requester, remote).await;
        if serves_peer
            && let Err(Error::TeamDocument { reason: TeamDocumentRejection::DocumentMismatch }) =
                &answer
        {
            eprintln!("{REFUSED_PREFIX}{document}{REFUSED_HINT}");
        }
        answer
    }

    async fn trusted_devices(&self) -> Result<Vec<String>, Error> {
        self.0.trusted_devices()
    }
}

async fn bind(
    target: &Target,
    take_ownership: bool,
) -> Result<(IrohReplica, Arc<PresenceHost>, TeamDocumentEndpoint), Failure> {
    let replica = target.local()?.peer_document_replica()?;
    let replica = Arc::new(if take_ownership { replica.taking_ownership() } else { replica });
    let trusted = Arc::clone(&replica);
    let (endpoint, presence) =
        bind_team_endpoint(replica.key(), move || trusted.trusted_devices()).await?;
    Ok((IrohReplica(replica), presence, endpoint))
}

fn skipped_warning(
    skipped: &[git_engine::SkippedTeamDocumentRef],
    warning: Option<String>,
) -> Option<String> {
    if skipped.is_empty() {
        return warning;
    }
    let entries = skipped.iter().map(skipped_entry_text).collect::<Vec<_>>();
    let skipped = format!("{SKIPPED_PREFIX}{}", entries.join(SKIPPED_SEPARATOR));
    Some(match warning {
        Some(existing) => format!("{existing}\n{skipped}"),
        None => skipped,
    })
}

fn announce(endpoint: &TeamDocumentEndpoint) -> (EndpointAnnouncement, String) {
    let sockets: Vec<String> = endpoint.bound_sockets().iter().map(ToString::to_string).collect();
    let text = format!("{ENDPOINT_PREFIX}{} {}", endpoint.id(), sockets.join(" "));
    (EndpointAnnouncement { id: endpoint.id(), sockets }, text)
}

#[derive(Serialize)]
struct EndpointAnnouncement {
    id: String,
    sockets: Vec<String>,
}

#[derive(Serialize)]
struct PeerSynced {
    document: String,
    peers: Vec<PeerOutcome>,
}

#[derive(Serialize)]
struct PeerOutcome {
    peer: String,
    skipped: Vec<git_engine::SkippedTeamDocumentRef>,
    error: Option<String>,
}
