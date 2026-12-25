use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use providers::team_document_iroh::{DeviceId, TeamDocumentEndpoint};
use shared_errors::{Error, Result, TransportCause};
use store::SqlStore;
use team_docs::RelayedPresence;
use tokio::task::{JoinError, JoinSet};
use tokio::time::{Instant, MissedTickBehavior, sleep_until};
use workspace_runtime::live_spaces::SPACE_COLLECT_DELAY;
use workspace_runtime::presence::{
    PresenceContext, PresenceHost, PresenceMember, PresenceState, programme_document,
};
use workspace_runtime::space_presence::SpacePresence;
use workspace_runtime::space_programmes::is_shared_programme;
use workspace_runtime::team_document_sync::peer_routes;

const PRESENCE_NAME_HEX_CHARS: usize = 8;
const PRESENCE_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);
const LINK_INTERVAL: Duration = Duration::from_secs(1);
const FIRST_REDIAL: Duration = Duration::from_secs(2);
const SLOWEST_REDIAL: Duration = Duration::from_secs(15);
const STEADY_LINK: Duration = Duration::from_secs(30);
const NOT_RESOLVED: &str = "the presence of a programme could not be prepared";
const NOT_DRIVEN: &str = "a step of live presence failed";
const NO_ROUTE: &str = "the addresses of a space member could not be read";
const NOT_HEARD: &str = "a relayed presence frame was dropped";
const NOT_LINKED: &str = "a space member was not reached for presence";

struct Attempt {
    since: Instant,
    wait: Duration,
    running: bool,
}

struct Links {
    endpoint: Arc<TeamDocumentEndpoint>,
    host: Arc<PresenceHost>,
    room: Arc<SpacePresence>,
    store: Arc<SqlStore>,
    attempts: HashMap<DeviceId, Attempt>,
    running: JoinSet<DeviceId>,
    linking: bool,
}

fn logged<T>(outcome: Result<T>) -> Option<T> {
    outcome.inspect_err(|error| tracing::warn!(%error, "{NOT_DRIVEN}")).ok()
}

impl Links {
    fn addresses(&self, peer: &DeviceId) -> Vec<SocketAddr> {
        peer_routes(&self.store, vec![peer.to_hex()], self.host.hub().own())
            .inspect_err(|error| {
                tracing::warn!(peer = %peer.to_hex(), %error, "{NO_ROUTE}");
            })
            .into_iter()
            .flatten()
            .flat_map(|(_, addresses)| addresses)
            .collect()
    }

    fn dial(&mut self) -> Result<()> {
        let links = self.endpoint.presence_links();
        let devices = self.room.devices()?;
        self.linking = !devices.is_empty();
        links.retain(&devices)?;
        let linked = links.linked()?;
        self.attempts.retain(|device, attempt| attempt.running || devices.contains(device));
        let wanted: Vec<DeviceId> = devices
            .difference(&linked)
            .filter(|device| {
                self.attempts
                    .get(*device)
                    .is_none_or(|last| !last.running && last.since.elapsed() >= last.wait)
            })
            .copied()
            .collect();
        for peer in wanted {
            let addresses = self.addresses(&peer);
            let reachable = !addresses.is_empty() || self.endpoint.has_relay();
            let wait = self
                .attempts
                .get(&peer)
                .map_or(FIRST_REDIAL, |last| (last.wait * 2).min(SLOWEST_REDIAL));
            self.attempts.insert(peer, Attempt { since: Instant::now(), wait, running: reachable });
            if !reachable {
                continue;
            }
            let (endpoint, host) = (Arc::clone(&self.endpoint), Arc::clone(&self.host));
            self.running.spawn(async move {
                if let Err(error) = endpoint.link_presence(host.as_ref(), peer, &addresses).await {
                    tracing::debug!(peer = %peer.to_hex(), %error, "{NOT_LINKED}");
                }
                peer
            });
        }
        Ok(())
    }

    fn ended(&mut self, peer: std::result::Result<DeviceId, JoinError>) -> Result<()> {
        let peer = peer.map_err(|error| Error::Ipc { detail: error.to_string() })?;
        if let Some(attempt) = self.attempts.get_mut(&peer) {
            if attempt.since.elapsed() >= STEADY_LINK {
                attempt.wait = FIRST_REDIAL;
            }
            attempt.since = Instant::now();
            attempt.running = false;
        }
        Ok(())
    }

    fn hear_relayed(&self, frame: RelayedPresence) -> Result<()> {
        let direct = self.endpoint.presence_links().linked()?;
        self.room.hear_relayed(frame, &direct)
    }

    fn send(&self) -> Result<()> {
        for delivery in self.room.deliveries()? {
            self.endpoint.presence_links().send(&delivery.devices, &delivery.frame)?;
        }
        Ok(())
    }
}

async fn resolve(room: &SpacePresence) -> Option<Instant> {
    let error = room.resolve().await.err()?;
    tracing::warn!(%error, "{NOT_RESOLVED}");
    Some(Instant::now() + SLOWEST_REDIAL)
}

pub async fn drive_presence(
    endpoint: Arc<TeamDocumentEndpoint>,
    host: Arc<PresenceHost>,
    room: Arc<SpacePresence>,
    store: Arc<SqlStore>,
) {
    logged(endpoint.presence_links().retain(&HashSet::new()));
    let mut changes = store.follow_profile_changes();
    let mut ticks = tokio::time::interval(LINK_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let (mut following, mut sending) = (true, true);
    let mut links = Links {
        endpoint,
        host,
        room: Arc::clone(&room),
        store,
        attempts: HashMap::new(),
        running: JoinSet::new(),
        linking: false,
    };
    let mut stale_at = Some(Instant::now());
    loop {
        let collected = async {
            match stale_at {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = room.aimed() => {
                stale_at = resolve(&room).await;
                logged(links.dial());
            }
            changed = changes.changed(), if following && stale_at.is_none() => {
                following = logged(changed).is_some();
                stale_at = following.then(|| Instant::now() + SPACE_COLLECT_DELAY);
            }
            () = collected => {
                stale_at = resolve(&room).await;
                logged(links.dial());
            }
            Some(frame) = room.relay().received() => {
                if let Err(error) = links.hear_relayed(frame) {
                    tracing::debug!(%error, "{NOT_HEARD}");
                }
            }
            due = room.due(), if sending => {
                sending = logged(due).is_some();
                if sending {
                    logged(links.send());
                }
            }
            Some(ended) = links.running.join_next() => {
                logged(links.ended(ended));
            }
            _ = ticks.tick(), if links.linking => {
                logged(links.dial());
            }
        }
    }
}

pub struct ProgrammeExchange {
    pub members: Vec<PresenceMember>,
    pub unreached: Vec<(Option<DeviceId>, Error)>,
}

pub async fn exchange_programme_presence(
    endpoint: &Arc<TeamDocumentEndpoint>,
    host: &Arc<PresenceHost>,
    store: &SqlStore,
    programme: String,
) -> Result<ProgrammeExchange> {
    if is_shared_programme(&programme) {
        return Ok(ProgrammeExchange { members: Vec::new(), unreached: Vec::new() });
    }
    let document = programme_document(&programme);
    let hub = host.hub();
    let own = hub.own();
    let display_name = own.to_hex().chars().take(PRESENCE_NAME_HEX_CHARS).collect();
    hub.set_local(
        &document,
        PresenceState { display_name, context: PresenceContext::Programme(programme) },
    )?;
    let mut exchanges = JoinSet::new();
    let trusted = store::list_all_trusted_devices(store)?;
    for (peer, addresses) in peer_routes(store, trusted, own)? {
        let endpoint = Arc::clone(endpoint);
        let host = Arc::clone(host);
        let document = document.clone();
        exchanges.spawn(async move {
            let result = tokio::time::timeout(
                PRESENCE_EXCHANGE_TIMEOUT,
                endpoint.exchange_presence(&*host, &document, &peer, &addresses),
            )
            .await
            .map_err(|_| Error::Transport {
                host: peer.to_hex(),
                username: None,
                cause: TransportCause::TimedOut,
            })
            .and_then(std::convert::identity);
            result.map_err(|error| (peer, error))
        });
    }
    let mut unreached = Vec::new();
    while let Some(finished) = exchanges.join_next().await {
        match finished {
            Ok(Ok(())) => {}
            Ok(Err((peer, error))) => unreached.push((Some(peer), error)),
            Err(error) => unreached.push((None, Error::Ipc { detail: error.to_string() })),
        }
    }
    Ok(ProgrammeExchange { members: hub.members(&document)?, unreached })
}
