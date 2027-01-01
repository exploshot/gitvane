use crate::copy;
use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use git_engine::Converged;
use gitvane_core::team_document_endpoint::{
    PeerDocumentReplica, bind_team_endpoint, skipped_entry_text, sync_generations,
};
use providers::team_document_iroh::{TeamDocumentEndpoint, TeamDocumentReplica};
use serde::Serialize;
use shared_errors::{Error, TeamDocumentRejection};
use std::net::SocketAddr;
use std::sync::Arc;
use store::ReboundTeamDocuments;
use team_docs::{DeviceId, TeamDocumentKind};
use workspace_runtime::presence::PresenceHost;
use workspace_runtime::team_document_sync::{TeamDocumentSyncRequest, peer_ref_name};
use workspace_runtime::team_identity::{RebindPlan, rebind_documents, rebind_plan};

const CREATE_ABOUT: &str = "Create a signed team document bound to this repository";
const SYNC_ABOUT: &str = "Publish, push, fetch and merge a team document";
const REBIND_ABOUT: &str = "Move every team document of the repository that held this one here, with \
     its trusted devices, after that repository was cloned again or moved";
const REBIND_CONFIRM_HELP: &str =
    "Confirm that the checkout that held the documents no longer exists";
const DOCUMENT_HELP: &str = "Document identifier";
const CREATE_COMMAND: &str = "team-document.create";
const REBIND_COMMAND: &str = "team-document.rebind";
const REBIND_LINE_SEPARATOR: &str = "\n";
const REBIND_SEPARATOR: &str = ", ";
const SYNC_COMMAND: &str = "team-document.sync";
const SKIPPED_SEPARATOR: &str = "; ";
const SERVE_COMMAND: &str = "team-document.serve";
const TAKE_OWNERSHIP_HELP: &str =
    "Take the document from another repository; reviews of both repositories are then shared";
const SYNC_PEER_COMMAND: &str = "team-document.sync-peer";
const ENDPOINT_PREFIX: &str = "iroh endpoint ";
const DEFAULT_REMOTE: &str = "origin";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TeamDocumentCommand {
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(help = DOCUMENT_HELP, value_parser = crate::parse_text)]
        document: String,
    },
    #[command(about = REBIND_ABOUT)]
    Rebind {
        #[arg(help = DOCUMENT_HELP, value_parser = crate::parse_text)]
        document: String,
        #[arg(long, help = REBIND_CONFIRM_HELP)]
        old_checkout_is_gone: bool,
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

fn unconfirmed(plan: &RebindPlan) -> Failure {
    let mut warning = copy::team_document_rebind_unconfirmed(
        plan.documents,
        plan.trusted_devices,
        &plan.repository,
    );
    if !plan.unreachable.is_empty() {
        warning.push_str(&copy::team_document_unreachable(plan.unreachable.join(REBIND_SEPARATOR)));
    }
    let error = Error::TeamDocument { reason: TeamDocumentRejection::RebindUnconfirmed };
    Failure::LocalWithWarning { error: Box::new(error), warning }
}

fn rebound_text(rebound: &ReboundTeamDocuments) -> String {
    let joined =
        |documents: &[String]| (!documents.is_empty()).then(|| documents.join(REBIND_SEPARATOR));
    [
        joined(&rebound.documents).map(copy::team_document_moved),
        joined(&rebound.contested).map(copy::team_document_moved_contested),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(REBIND_LINE_SEPARATOR)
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
            let text = copy::team_document_created_line(&document, &created.id);
            Ok(Output::new(CREATE_COMMAND, &created, text)?)
        }
        TeamDocumentCommand::Rebind { document, old_checkout_is_gone } => {
            let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
            let admission = target.local()?.admission()?;
            let Some(plan) = rebind_plan(&store, &admission, &document)? else {
                let unchanged = ReboundTeamDocuments::default();
                let text = copy::team_document_unchanged(&document);
                return Output::new(REBIND_COMMAND, &unchanged, text);
            };
            if !old_checkout_is_gone {
                return Err(unconfirmed(&plan));
            }
            let rebound = rebind_documents(&store, &admission, &plan)?;
            Ok(Output::new(REBIND_COMMAND, &rebound, rebound_text(&rebound))?)
        }
        TeamDocumentCommand::Sync { document, on_remote, take_ownership } => {
            let request =
                TeamDocumentSyncRequest { remote_name: on_remote, document, take_ownership };
            let (outcome, warning) = target.local()?.team_document_sync(request).await?;
            let text = copy::team_document_synced(
                &outcome.document,
                peer_ref_name(outcome.peer),
                outcome.merged_updates,
                outcome.records,
            );
            let warning = skipped_warning(&outcome.skipped, warning);
            Ok(Output::new(SYNC_COMMAND, &outcome, text)?.with_warning(warning))
        }
        TeamDocumentCommand::Serve => {
            let (replica, presence, endpoint) = bind(target, false).await?;
            let (announcement, text) = announce(&endpoint);
            eprintln!("{text}");
            let ended = tokio::select! {
                served = endpoint.serve(Arc::new(ServingReplica(replica)), presence) => served,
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
                let peer = peer.as_deref().map(DeviceId::from_hex).transpose()?;
                if address.is_empty() {
                    endpoint.relay_settled().await;
                }
                let routes = replica.0.sync_routes(peer, &address, endpoint.has_relay())?;
                sync_generations(&endpoint, replica.as_ref(), &document, &routes).await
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
            let text = copy::team_document_peers_synced(synced, peers.len(), &document);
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

struct ServingReplica(Arc<PeerDocumentReplica>);

impl TeamDocumentReplica for ServingReplica {
    async fn converge(
        &self,
        document: String,
        requester: DeviceId,
        remote: Option<Vec<u8>>,
    ) -> Result<Converged, Error> {
        if TeamDocumentKind::for_document(&document) == Some(TeamDocumentKind::CodeNotes) {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::DocumentMismatch });
        }
        let serves_peer = remote.is_some();
        let answer = self.0.converge(document.clone(), requester, remote).await;
        if serves_peer
            && let Err(Error::TeamDocument { reason: TeamDocumentRejection::DocumentMismatch }) =
                &answer
        {
            eprintln!("{}", copy::team_document_refused(&document));
        }
        answer
    }

    async fn trusted_devices(&self) -> Result<Vec<String>, Error> {
        self.0.trusted_devices().await
    }
}

async fn bind(
    target: &Target,
    take_ownership: bool,
) -> Result<(Arc<PeerDocumentReplica>, Arc<PresenceHost>, TeamDocumentEndpoint), Failure> {
    let replica = target.local()?.peer_document_replica()?;
    let replica = if take_ownership { replica.taking_ownership() } else { replica };
    let replica = Arc::new(PeerDocumentReplica(replica));
    let trusted = Arc::clone(&replica);
    let store = Arc::new(store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?);
    let (endpoint, presence) = bind_team_endpoint(
        replica.0.key(),
        move || trusted.0.trusted_devices(),
        None,
        store,
        crate::BUILD_ACCOUNT_RELAY_URL,
    )
    .await?;
    Ok((replica, presence, endpoint))
}

fn skipped_warning(
    skipped: &[git_engine::SkippedTeamDocumentRef],
    warning: Option<String>,
) -> Option<String> {
    if skipped.is_empty() {
        return warning;
    }
    let entries = skipped.iter().map(skipped_entry_text).collect::<Vec<_>>();
    let skipped = copy::team_document_skipped_line(entries.join(SKIPPED_SEPARATOR));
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
