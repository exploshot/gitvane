use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use git_engine::Converged;
use providers::team_document_iroh::{TeamDocumentEndpoint, TeamDocumentReplica};
use serde::Serialize;
use shared_errors::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use team_docs::DeviceId;
use workspace_runtime::team_document_sync::{
    PeerDocumentReplica, TeamDocumentSyncRequest, peer_ref_name,
};

const SYNC_COMMAND: &str = "team-document.sync";
const SYNC_COMPLETE: &str = "Synced team document";
const SKIPPED_PREFIX: &str = "skipped team document refs: ";
const SKIPPED_SEPARATOR: &str = "; ";
const SERVE_COMMAND: &str = "team-document.serve";
const SYNC_PEER_COMMAND: &str = "team-document.sync-peer";
const ENDPOINT_PREFIX: &str = "iroh endpoint ";
const PEER_SYNCED_PREFIX: &str = "Synced team document over iroh with ";
const DEFAULT_REMOTE: &str = "origin";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum TeamDocumentCommand {
    #[command(about = "Publish, push, fetch and merge a team document")]
    Sync {
        #[arg(help = "Document identifier", value_parser = crate::parse_text)]
        document: String,
        #[arg(
            long,
            default_value = DEFAULT_REMOTE,
            help = "Remote to sync with",
            value_parser = crate::parse_text
        )]
        remote: String,
    },
    #[command(about = "Serve team documents to trusted iroh peers until interrupted")]
    Serve,
    #[command(about = "Sync a team document with a trusted iroh peer")]
    SyncPeer {
        #[arg(help = "Document identifier", value_parser = crate::parse_text)]
        document: String,
        #[arg(long, help = "Trusted device id of the peer", value_parser = crate::parse_text)]
        peer: String,
        #[arg(long, help = "Socket address of the peer, ip:port")]
        address: SocketAddr,
    },
}

pub async fn run(command: TeamDocumentCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        TeamDocumentCommand::Sync { document, remote } => {
            let request = TeamDocumentSyncRequest { remote_name: remote, document };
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
            let (replica, endpoint) = bind(target).await?;
            let replica = Arc::new(replica);
            let (announcement, text) = announce(&endpoint);
            eprintln!("{text}");
            tokio::select! {
                served = endpoint.serve(replica) => served?,
                interrupt = tokio::signal::ctrl_c() => {
                    interrupt.map_err(|error| Error::Ipc { detail: error.to_string() })?
                }
            }
            endpoint.close().await;
            Ok(Output::new(SERVE_COMMAND, &announcement, text)?)
        }
        TeamDocumentCommand::SyncPeer { document, peer, address } => {
            let (replica, endpoint) = bind(target).await?;
            let skipped = endpoint
                .sync_with(&replica, &document, &DeviceId::from_hex(&peer)?, address)
                .await?;
            let text = format!("{PEER_SYNCED_PREFIX}{peer}: {document}");
            let warning = skipped_warning(&skipped, None);
            Ok(Output::new(SYNC_PEER_COMMAND, &PeerSynced { document, peer, skipped }, text)?
                .with_warning(warning))
        }
    }
}

struct IrohReplica(PeerDocumentReplica);

impl TeamDocumentReplica for IrohReplica {
    async fn converge(
        &self,
        document: String,
        remote: Option<Vec<u8>>,
    ) -> Result<Converged, Error> {
        self.0.converge(document, remote).await
    }

    async fn trusted_devices(&self) -> Result<Vec<String>, Error> {
        self.0.trusted_devices()
    }
}

async fn bind(target: &Target) -> Result<(IrohReplica, TeamDocumentEndpoint), Failure> {
    let replica = target.local()?.peer_document_replica()?;
    let endpoint = TeamDocumentEndpoint::bind(replica.key()).await?;
    Ok((IrohReplica(replica), endpoint))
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

fn skipped_entry_text(entry: &git_engine::SkippedTeamDocumentRef) -> String {
    match &entry.cause {
        Some(cause) => format!("{}: {} ({cause})", entry.ref_name, entry.reason),
        None => format!("{}: {}", entry.ref_name, entry.reason),
    }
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
    peer: String,
    skipped: Vec<git_engine::SkippedTeamDocumentRef>,
}
