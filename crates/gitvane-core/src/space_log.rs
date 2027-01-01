use std::collections::{BTreeMap, BTreeSet, HashMap};

use engine_git::network_timeouts::NetworkTimeouts;
use providers::gitvane_account::RelayClient;
use providers::oauth::secret::OAuthSecret;
use providers::relay_session::{BlobHash, IndexEntry, RelaySession, RelaySessionEvent};
use providers::relay_spaces::{RelayRole, RelaySpace};
use serde::Serialize;
use shared_errors::{RelayRefusal, RelaySpaceError, Result};
use shared_types::QuotaClaim;
use store::SpaceHash;
use team_docs::{DeviceId, RelayedPresence, SpaceId, Zeroizing, refuse};
use tokio::sync::{broadcast, mpsc};
use workspace_runtime::gitvane_account::{AccountEvent, AccountWatch, RelayFuture, WatchHint};
use workspace_runtime::space_admin::{AccessCut, SpaceAccount};
use workspace_runtime::space_log::{Replacement, SpaceLog};

fn sequence<A, B: TryFrom<A>>(value: A) -> Result<B> {
    B::try_from(value).map_err(|_| refuse(RelaySpaceError::Malformed))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SpaceAccountName {
    pub provider: String,
    pub subject: String,
}

pub(crate) struct RelaySpaceAccount {
    client: RelayClient,
    token: OAuthSecret,
    origin: String,
}

impl RelaySpaceAccount {
    pub(crate) fn new(client: RelayClient, token: OAuthSecret) -> Self {
        let origin = client.origin().text();
        Self { client, token, origin }
    }

    pub(crate) async fn list_spaces(&self) -> Result<Vec<RelaySpace>> {
        self.client.list_spaces(&self.token).await
    }

    pub(crate) async fn delete_space(&self, space: SpaceId) -> Result<()> {
        self.client.delete_space(&self.token, space).await
    }

    pub(crate) async fn account_names(
        &self,
        space: SpaceId,
    ) -> Result<BTreeMap<String, SpaceAccountName>> {
        let members = self.client.list_members(&self.token, space).await?;
        let devices = self.client.list_space_devices(&self.token, space).await?;
        Ok(devices
            .into_iter()
            .filter(|device| device.active)
            .filter_map(|device| {
                let member = members.iter().find(|member| member.account == device.account)?;
                let name = SpaceAccountName {
                    provider: member.provider.clone(),
                    subject: member.subject.clone(),
                };
                Some((device.endpoint_key?.to_hex(), name))
            })
            .collect())
    }

    pub(crate) async fn leave_space(&self, space: SpaceId, device: DeviceId) -> Result<()> {
        let devices = self.client.list_space_devices(&self.token, space).await?;
        let own = devices
            .iter()
            .find(|listed| listed.active && listed.endpoint_key == Some(device))
            .ok_or_else(|| refuse(RelaySpaceError::UnknownDevice))?;
        self.client.remove_member(&self.token, space, own.account).await
    }
}

impl SpaceAccount for RelaySpaceAccount {
    fn origin(&self) -> &str {
        &self.origin
    }

    fn create_space(&mut self) -> RelayFuture<'_, SpaceId> {
        Box::pin(self.client.create_space(&self.token))
    }

    fn create_invite(&mut self, space: SpaceId) -> RelayFuture<'_, Zeroizing<String>> {
        Box::pin(async move {
            let invite = self.client.create_invite(&self.token, space).await?;
            Ok(Zeroizing::new(invite.expose().to_owned()))
        })
    }

    fn accept_invite<'a>(&'a mut self, invite: &'a str) -> RelayFuture<'a, SpaceId> {
        Box::pin(
            async move { self.client.accept_invite(&self.token, &OAuthSecret::new(invite)?).await },
        )
    }

    fn cut_access<'a>(&'a mut self, space: SpaceId, cut: &'a AccessCut) -> RelayFuture<'a, ()> {
        Box::pin(async move {
            let devices = self.client.list_space_devices(&self.token, space).await?;
            match cut {
                AccessCut::Device(removed) => {
                    let signed_in = devices
                        .iter()
                        .any(|device| device.active && device.endpoint_key == Some(*removed));
                    if signed_in {
                        return Err(refuse(RelaySpaceError::Relay(RelayRefusal::Forbidden)));
                    }
                }
                AccessCut::Member(removed) => {
                    let accounts: BTreeSet<_> = devices
                        .iter()
                        .filter(|device| {
                            device.endpoint_key.is_some_and(|key| removed.contains(&key))
                        })
                        .map(|device| device.account)
                        .collect();
                    for account in accounts {
                        self.client.remove_member(&self.token, space, account).await?;
                    }
                }
            }
            Ok(())
        })
    }
}

pub(crate) struct RelaySpaceLog {
    client: RelayClient,
    token: OAuthSecret,
    owned: HashMap<SpaceId, bool>,
    session: RelaySession,
    hints: Option<broadcast::Sender<WatchHint>>,
}

impl RelaySpaceLog {
    fn session(&mut self) -> &mut RelaySession {
        if let Some(listeners) = &self.hints {
            for hint in self.session.take_hints() {
                drop(listeners.send(WatchHint::Repository(hint)));
            }
        }
        &mut self.session
    }

    async fn is_owner(&mut self, space: SpaceId) -> Result<bool> {
        if let Some(owned) = self.owned.get(&space) {
            return Ok(*owned);
        }
        let spaces = self.client.list_spaces(&self.token).await?;
        let owned = spaces.iter().any(|held| held.id == space && held.role == RelayRole::Owner);
        self.owned.insert(space, owned);
        Ok(owned)
    }

    async fn granted(&mut self, space: SpaceId, claim: QuotaClaim) -> Result<QuotaClaim> {
        if claim == QuotaClaim::OwnerReserve && !self.is_owner(space).await? {
            return Ok(QuotaClaim::Normal);
        }
        Ok(claim)
    }
}

impl SpaceLog for RelaySpaceLog {
    fn checks_relied_entries(&self) -> bool {
        self.session.checks_relied_entries()
    }

    fn owns(&mut self, space: SpaceId) -> RelayFuture<'_, bool> {
        Box::pin(self.is_owner(space))
    }

    fn entries_after(
        &mut self,
        space: SpaceId,
        after: u64,
    ) -> RelayFuture<'_, Vec<(u64, SpaceHash)>> {
        Box::pin(async move {
            self.session()
                .entries_after(space, sequence(after)?)
                .await?
                .into_iter()
                .map(|entry| Ok((sequence(entry.seq)?, entry.blob.to_bytes()?)))
                .collect()
        })
    }

    fn get(&mut self, space: SpaceId, hash: SpaceHash) -> RelayFuture<'_, Vec<u8>> {
        Box::pin(async move { self.session().get(space, &BlobHash::from_bytes(&hash)).await })
    }

    fn put<'a>(
        &'a mut self,
        space: SpaceId,
        bytes: &'a [u8],
        claim: QuotaClaim,
    ) -> RelayFuture<'a, SpaceHash> {
        Box::pin(async move {
            let claim = self.granted(space, claim).await?;
            self.session().put(space, bytes, claim).await?.to_bytes()
        })
    }

    fn append(
        &mut self,
        space: SpaceId,
        hash: SpaceHash,
        claim: QuotaClaim,
    ) -> RelayFuture<'_, u64> {
        Box::pin(async move {
            let claim = self.granted(space, claim).await?;
            sequence(self.session().append(space, &BlobHash::from_bytes(&hash), claim).await?)
        })
    }

    fn replace<'a>(
        &'a mut self,
        space: SpaceId,
        Replacement { entry, seqs, relies_on }: &'a Replacement,
        claim: QuotaClaim,
    ) -> RelayFuture<'a, u64> {
        Box::pin(async move {
            let [seqs, relies_on] = [seqs, relies_on]
                .map(|named| named.iter().copied().map(sequence).collect::<Result<Vec<i64>>>());
            sequence(self.session().replace(space, entry, &seqs?, &relies_on?, claim).await?)
        })
    }

    fn shares_code_index(&self) -> bool {
        self.session.offers_code_index()
    }

    fn index_put<'a>(
        &'a mut self,
        space: SpaceId,
        entries: &'a [(SpaceHash, SpaceHash)],
    ) -> RelayFuture<'a, ()> {
        Box::pin(async move {
            let entries: Vec<IndexEntry> = entries
                .iter()
                .map(|(id, blob)| IndexEntry {
                    id: BlobHash::from_bytes(id),
                    blob: BlobHash::from_bytes(blob),
                })
                .collect();
            self.session().index_put(space, &entries).await
        })
    }

    fn index_get<'a>(
        &'a mut self,
        space: SpaceId,
        ids: &'a [SpaceHash],
    ) -> RelayFuture<'a, Vec<(SpaceHash, SpaceHash)>> {
        Box::pin(async move {
            let ids: Vec<BlobHash> = ids.iter().map(BlobHash::from_bytes).collect();
            self.session()
                .index_get(space, &ids)
                .await?
                .into_iter()
                .map(|entry| Ok((entry.id.to_bytes()?, entry.blob.to_bytes()?)))
                .collect()
        })
    }
}

pub(crate) struct SpaceConnection {
    pub(crate) account: RelaySpaceAccount,
    pub(crate) log: RelaySpaceLog,
}

impl SpaceConnection {
    pub(crate) async fn open(account: RelaySpaceAccount, limits: &NetworkTimeouts) -> Result<Self> {
        let session = account.client.session(&account.token, limits).await?;
        let (client, token) = (account.client.clone(), account.token.clone());
        let log = RelaySpaceLog { client, token, owned: HashMap::new(), session, hints: None };
        Ok(Self { account, log })
    }

    pub(crate) fn reporting(mut self, hints: broadcast::Sender<WatchHint>) -> Self {
        self.log.hints = Some(hints);
        self
    }
}

impl AccountWatch for SpaceConnection {
    fn hand_presence_to(&mut self, sink: mpsc::Sender<RelayedPresence>) -> bool {
        self.log.session.hand_presence_to(sink)
    }

    fn send_presence<'a>(
        &'a mut self,
        space: SpaceId,
        frame: Option<&'a [u8]>,
    ) -> RelayFuture<'a, ()> {
        Box::pin(self.log.session.send_presence(space, frame))
    }

    fn next_event(&mut self) -> RelayFuture<'_, Option<AccountEvent>> {
        Box::pin(async move {
            Ok(self.log.session.next_event().await?.map(|event| match event {
                RelaySessionEvent::Watch(event) => AccountEvent::Watch(event),
                RelaySessionEvent::Log { space } => AccountEvent::SpaceLog(space),
            }))
        })
    }

    fn spaces(&mut self) -> (&mut dyn SpaceAccount, &mut dyn SpaceLog) {
        (&mut self.account, &mut self.log)
    }
}
