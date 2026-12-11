use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use providers::team_document_iroh::{TeamDocumentEndpoint, TeamDocumentReplica};
use serde::Serialize;
use std::net::SocketAddr;
use std::sync::Arc;
use team_docs::DeviceId;
use workspace_runtime::team_document_sync::{TeamDocumentSyncRequest, peer_ref_name};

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
        TeamDocumentCommand::Sync { document, remote } => sync(target, document, remote).await,
        TeamDocumentCommand::Serve => {
            let replica = Arc::new(StoreBackedReplica::open(target)?);
            let endpoint = TeamDocumentEndpoint::bind(&replica.key).await?;
            let (announcement, text) = announce(&endpoint);
            println!("{text}");
            endpoint.serve(replica).await?;
            Ok(Output::new(SERVE_COMMAND, &announcement, text)?)
        }
        TeamDocumentCommand::SyncPeer { document, peer, address } => {
            let replica = StoreBackedReplica::open(target)?;
            let endpoint = TeamDocumentEndpoint::bind(&replica.key).await?;
            endpoint.sync_with(&replica, &document, &DeviceId::from_hex(&peer)?, address).await?;
            let text = format!("{PEER_SYNCED_PREFIX}{peer}: {document}");
            Ok(Output::new(SYNC_PEER_COMMAND, &PeerSynced { document, peer }, text)?)
        }
    }
}

async fn sync(target: &Target, document: String, remote: String) -> Result<Output, Failure> {
    let local = target.local()?;
    let peer = local.team_document_peer(&document).await?;
    let request = TeamDocumentSyncRequest {
        remote_name: remote,
        document,
        peer,
        environment: git_engine::GitEnvironmentPolicy::HonourCaller,
    };
    let (outcome, warning) = local.team_document_sync(request).await?;
    let text = format!(
        "{SYNC_COMPLETE} {} as peer {}: {} update(s) merged, {} node(s)",
        outcome.document,
        peer_ref_name(peer),
        outcome.merged_updates,
        outcome.nodes
    );
    let warning = match (warning, outcome.skipped.is_empty()) {
        (warning, true) => warning,
        (warning, false) => {
            let skipped = format!("{SKIPPED_PREFIX}{}", outcome.skipped.join(SKIPPED_SEPARATOR));
            match warning {
                Some(existing) => Some(format!("{existing}\n{skipped}")),
                None => Some(skipped),
            }
        }
    };
    Ok(Output::new(SYNC_COMMAND, &outcome, text)?.with_warning(warning))
}

struct StoreBackedReplica {
    template: workspace_runtime::team_document_sync::TeamDocumentReplica,
    repository: String,
    store: store::SqlStore,
    key: team_docs::DeviceKey,
}

impl StoreBackedReplica {
    fn open(target: &Target) -> Result<Self, Failure> {
        let (template, repository) = target.local()?.team_document_replica()?;
        let store = store::open_peer_sql_store(&workspace_runtime::app_data::app_data_dir()?)?;
        let key = workspace_runtime::team_identity::local_device_key(&store)?;
        Ok(Self { template, repository, store, key })
    }
}

impl TeamDocumentReplica for StoreBackedReplica {
    async fn converge(
        &self,
        document: String,
        remote: Option<Vec<u8>>,
    ) -> shared_errors::Result<Vec<u8>> {
        let peer = self.store.team_document_peer(self.repository.clone(), document.clone()).await?;
        let replica = workspace_runtime::team_document_sync::TeamDocumentReplica {
            peer,
            ..self.template.clone()
        };
        replica.converge(document, remote).await
    }

    async fn trusted_devices(&self) -> shared_errors::Result<Vec<String>> {
        store::list_trusted_devices(&self.store)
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
}
