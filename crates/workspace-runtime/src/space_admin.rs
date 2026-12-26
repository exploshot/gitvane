use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use serde::{Serialize, Serializer};
use shared_errors::{Error, RelayRefusal, RelaySpaceError, Result};
use shared_types::{QuotaClaim, SpaceDevice, SpaceRole, SpaceStatus};
use store::{
    SqlStore, StoredSpace, StoredSpaceAdminWork, StoredSpaceChange, StoredSpaceEntry,
    StoredSpaceEntryKind, StoredSpaceEntryState, StoredSpaceSeat,
};
use team_docs::{
    AdmissionCode, DeviceCode, DeviceId, EntryHeader, RecordChange, RecordId, RecoveryKey, Seat,
    SpaceChange, SpaceEntry, SpaceId, SpaceIdentity, SpaceKeys, Zeroizing, device_hex, devices_hex,
    refuse,
};

use crate::blocking::run_blocking;
use crate::gitvane_account::RelayFuture;
use crate::local_review_quality::timestamp;
use crate::space_log::SpaceLog;
use crate::space_replica::{OpenSpace, SpaceReplica, accepted_record};
use crate::space_sync::{append_record, drain, list_log, send};

const OPERATION: &str = "space_admin";
const MAX_RECORD_ROUNDS: usize = 8;
const RECOVERY_LABEL: &str = "recovery code";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessCut {
    #[serde(serialize_with = "device_hex")]
    Device(DeviceId),
    #[serde(serialize_with = "devices_hex")]
    Member(Vec<DeviceId>),
}

pub trait SpaceAccount: Send {
    fn origin(&self) -> &str;
    fn create_space(&mut self) -> RelayFuture<'_, SpaceId>;
    fn create_invite(&mut self, space: SpaceId) -> RelayFuture<'_, Zeroizing<String>>;
    fn accept_invite<'a>(&'a mut self, invite: &'a str) -> RelayFuture<'a, SpaceId>;
    fn cut_access<'a>(&'a mut self, space: SpaceId, cut: &'a AccessCut) -> RelayFuture<'a, ()>;
}

#[derive(Debug, Clone, Copy)]
pub enum Removal {
    Device(DeviceId),
    MemberOf(DeviceId),
}

pub(crate) fn error_text<S: Serializer>(
    error: &Option<Error>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    error.as_ref().map(ToString::to_string).serialize(serializer)
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminOutcome {
    #[serde(serialize_with = "error_text")]
    pub access_refused: Option<Error>,
    #[serde(serialize_with = "error_text")]
    pub access_pending: Option<Error>,
    pub dropped_cuts: Vec<AccessCut>,
    pub held: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notices {
    pub changes: Vec<RecordChange>,
    pub replace_recovery_code: bool,
    pub share_programmes: bool,
}

type Cut = (StoredSpaceChange, Option<AccessCut>);

pub struct PastedDevice {
    code: DeviceCode,
    pasted_at: RecordId,
}

impl PastedDevice {
    pub fn device(&self) -> DeviceId {
        self.code.device()
    }

    pub fn label(&self) -> &str {
        self.code.label()
    }
}

pub struct SpaceOffer {
    keys: SpaceKeys,
    records: Vec<(u64, StoredSpaceEntry)>,
}

impl SpaceOffer {
    pub fn signer(&self) -> DeviceId {
        self.keys.head_signer()
    }

    pub fn status(&self) -> SpaceStatus {
        self.keys.status()
    }
}

#[must_use]
pub struct Recovered {
    replica: SpaceReplica,
    key: RecoveryKey,
}

impl Recovered {
    pub fn key(&self) -> &RecoveryKey {
        &self.key
    }

    pub async fn replace_code(
        mut self,
        account: &mut dyn SpaceAccount,
        log: &mut dyn SpaceLog,
    ) -> Result<SpaceReplica> {
        set_recovery(&mut self.replica, account, log, Some(&self.key)).await?;
        Ok(self.replica)
    }
}

pub async fn create(
    store: Arc<SqlStore>,
    identity: Arc<SpaceIdentity>,
    label: &str,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
) -> Result<SpaceReplica> {
    let space = account.create_space().await?;
    let (keys, genesis) = SpaceKeys::create(space, &identity, label)?;
    let work = StoredSpaceAdminWork { changes: Vec::new(), record: Some(genesis) };
    let offer = SpaceOffer { keys, records: Vec::new() };
    let mut replica = adopt(store, identity, offer, Some(work)).await?;
    resume(&mut replica, account, log).await?;
    Ok(replica)
}

pub async fn paste(replica: &mut SpaceReplica, code: &str) -> Result<PastedDevice> {
    let code = DeviceCode::decode(code)?;
    let pasted_at = replica.run(|open| Ok(open.keys.head())).await?;
    Ok(PastedDevice { code, pasted_at })
}

pub async fn admit(
    replica: &mut SpaceReplica,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
    pasted: &PastedDevice,
    seat: Seat,
) -> Result<AdmissionCode> {
    let change = StoredSpaceChange::Admit {
        device_code: pasted.code.encode()?,
        seat: match seat {
            Seat::Owner => StoredSpaceSeat::Owner,
            Seat::NewMember => StoredSpaceSeat::NewMember,
            Seat::SameMemberAs(device) => StoredSpaceSeat::SameMemberAs(*device.as_bytes()),
        },
        pasted_at: *pasted.pasted_at.as_bytes(),
    };
    commit(replica, account, log, change).await?;
    let space = replica.space();
    let record = replica.run(|open| Ok(open.keys.head())).await?;
    let invite = match seat {
        Seat::NewMember => Some(account.create_invite(space).await?),
        Seat::Owner | Seat::SameMemberAs(_) => None,
    };
    AdmissionCode::new(account.origin(), space, record, invite.as_ref().map(|token| token.as_str()))
}

pub async fn remove(
    replica: &mut SpaceReplica,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
    removal: Removal,
) -> Result<AdminOutcome> {
    let change = replica.run(move |open| Ok(removal_change(open, removal))).await??;
    commit(replica, account, log, change).await
}

pub async fn recovery_key(replica: &mut SpaceReplica) -> Result<RecoveryKey> {
    replica.run(|open| RecoveryKey::generate(open.keys.head())).await
}

pub async fn set_recovery(
    replica: &mut SpaceReplica,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
    recovery: Option<&RecoveryKey>,
) -> Result<AdminOutcome> {
    let code = recovery
        .map(|key| DeviceCode::new(&SpaceIdentity::of_recovery(key)?, RECOVERY_LABEL)?.encode())
        .transpose()?;
    let pin = recovery.map(RecoveryKey::record);
    let (held, head) = replica
        .run(move |open| {
            let held = pin.is_none_or(|record| open.keys.holds(record));
            Ok((held, *open.keys.head().as_bytes()))
        })
        .await?;
    if !held {
        return Err(refuse(RelaySpaceError::UnknownEpoch));
    }
    let change = StoredSpaceChange::Recovery(code.map(|code| (code, head)));
    commit(replica, account, log, change).await
}

pub async fn join(
    identity: &SpaceIdentity,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
    code: &AdmissionCode,
) -> Result<SpaceOffer> {
    if code.origin() != account.origin() {
        return Err(refuse(RelaySpaceError::WrongRelay));
    }
    let space = code.space();
    let accepted = match code.invite() {
        Some(invite) => account.accept_invite(invite).await,
        None => Ok(space),
    };
    if accepted.as_ref().is_ok_and(|accepted| *accepted != space) {
        return Err(refuse(RelaySpaceError::WrongSpace));
    }
    let records = match (logged_records(space, log).await, accepted) {
        (Err(_), Err(refused)) => return Err(refused),
        (records, _) => records?,
    };
    let bytes = records.iter().filter_map(|(_, row)| accepted_record(row));
    let keys = SpaceKeys::pinned(space, code.record(), identity, bytes)?;
    Ok(SpaceOffer { keys, records })
}

pub async fn unlock(
    recovery: &RecoveryKey,
    log: &mut dyn SpaceLog,
    space: SpaceId,
) -> Result<SpaceOffer> {
    let records = logged_records(space, log).await?;
    let bytes: Vec<&[u8]> = records.iter().filter_map(|(_, row)| accepted_record(row)).collect();
    let keys = SpaceKeys::followed(
        space,
        &SpaceIdentity::of_recovery(recovery)?,
        recovery.record(),
        &bytes,
    )?;
    Ok(SpaceOffer { keys, records })
}

pub async fn confirm(
    store: Arc<SqlStore>,
    identity: Arc<SpaceIdentity>,
    offer: SpaceOffer,
) -> Result<SpaceReplica> {
    adopt(store, identity, offer, None).await
}

pub async fn recover(
    store: Arc<SqlStore>,
    recovery: &RecoveryKey,
    identity: Arc<SpaceIdentity>,
    label: &str,
    offer: SpaceOffer,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
) -> Result<Recovered> {
    let key = RecoveryKey::generate(offer.keys.head())?;
    if offer.keys.role_of(identity.device_id()).is_some() {
        return Ok(Recovered { replica: confirm(store, identity, offer).await?, key });
    }
    let recovery = Arc::new(SpaceIdentity::of_recovery(recovery)?);
    let change = StoredSpaceChange::Admit {
        device_code: DeviceCode::new(&identity, label)?.encode()?,
        seat: StoredSpaceSeat::Owner,
        pasted_at: *offer.keys.head().as_bytes(),
    };
    let mut replica = confirm(Arc::clone(&store), recovery, offer).await?;
    commit(&mut replica, account, log, change).await?;
    replica
        .run(|open| {
            store::update_space(&open.store, open.space.as_bytes(), |space| {
                space.role = SpaceRole::Admin;
            })
        })
        .await?;
    Ok(Recovered { replica: SpaceReplica::open(store, identity, replica.space()).await?, key })
}

pub async fn notices(replica: &mut SpaceReplica) -> Result<Notices> {
    replica
        .run(|open| {
            let seen = RecordId::from_bytes(stored(open)?.seen);
            Ok(Notices {
                changes: open.keys.changes_since(seen),
                replace_recovery_code: open.keys.recovery_spent(),
                share_programmes: store::programmes_undecided(&open.store, open.space.as_bytes())?,
            })
        })
        .await
}

pub async fn mark_seen(replica: &mut SpaceReplica, record: RecordId) -> Result<()> {
    replica
        .run(move |open| {
            if !open.keys.holds(record) {
                return Err(refuse(RelaySpaceError::UnknownEpoch));
            }
            store::update_space(&open.store, open.space.as_bytes(), |space| {
                space.seen = *record.as_bytes();
            })
        })
        .await
}

pub async fn resume(
    replica: &mut SpaceReplica,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
) -> Result<AdminOutcome> {
    let space = replica.space();
    let mut outcome = AdminOutcome::default();
    let mut unanswered = Vec::new();
    let started = replica.run(|open| pending_cuts(open)).await?;
    if let Some(cuts) = &started {
        unanswered = cut_access(account, space, cuts, &mut outcome).await;
        append_pending(replica, log).await?;
        if cuts.iter().any(|(_, access)| access.is_some()) {
            outcome.held = send(replica, log, true).await?.held;
        }
    }
    let earlier =
        replica.run(|open| Ok(cuts_of(open, &stored(open)?.unanswered_cuts, true))).await?;
    if started.is_none() && earlier.is_empty() {
        return Ok(outcome);
    }
    let mut waiting = cut_access(account, space, &earlier, &mut outcome).await;
    waiting.extend(unanswered);
    let tried: Vec<StoredSpaceChange> = earlier.into_iter().map(|(change, _)| change).collect();
    outcome.dropped_cuts = replica.run(move |open| finish(open, &tried, &waiting)).await?;
    Ok(outcome)
}

async fn cut_access(
    account: &mut dyn SpaceAccount,
    space: SpaceId,
    cuts: &[Cut],
    outcome: &mut AdminOutcome,
) -> Vec<StoredSpaceChange> {
    let mut unanswered = Vec::new();
    for (change, access) in cuts {
        let Some(access) = access else { continue };
        match account.cut_access(space, access).await {
            Ok(()) => {}
            Err(refused) if is_definite(&refused) => outcome.access_refused = Some(refused),
            Err(error) => {
                outcome.access_pending = Some(error);
                unanswered.push(change.clone());
            }
        }
    }
    unanswered
}

fn is_definite(error: &Error) -> bool {
    matches!(
        error,
        Error::RelaySpace {
            reason: RelaySpaceError::Relay(RelayRefusal::Forbidden | RelayRefusal::NotFound)
        }
    )
}

async fn commit(
    replica: &mut SpaceReplica,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
    change: StoredSpaceChange,
) -> Result<AdminOutcome> {
    let unfinished = replica.run(|open| Ok(stored(open)?.admin_work.is_some())).await?;
    let earlier =
        if unfinished { resume(replica, account, log).await? } else { AdminOutcome::default() };
    let work = StoredSpaceAdminWork { changes: vec![change], record: None };
    replica.run(move |open| replace_work(open, None, Some(work))).await?;
    let mut outcome = resume(replica, account, log).await?;
    outcome.access_refused = outcome.access_refused.or(earlier.access_refused);
    outcome.dropped_cuts.extend(earlier.dropped_cuts);
    Ok(outcome)
}

async fn append_pending(replica: &mut SpaceReplica, log: &mut dyn SpaceLog) -> Result<()> {
    let mut made_here = None;
    for _ in 0..MAX_RECORD_ROUNDS {
        drain(replica, log).await?;
        if let Some(record) = made_here.take() {
            replica.run(move |open| mark_made_here(open, record)).await?;
        }
        let Some(record) = replica.run(|open| Ok(next_record(open))).await?? else {
            return Ok(());
        };
        append_record(replica.space(), log, &record, QuotaClaim::OwnerReserve).await?;
        made_here = Some(RecordId::of(&record));
    }
    Err(refuse(RelaySpaceError::Interrupted))
}

fn mark_made_here(open: &OpenSpace, record: RecordId) -> Result<()> {
    let seen = RecordId::from_bytes(stored(open)?.seen);
    let next = open.keys.changes_since(seen).first().map(|change| change.record);
    if next == Some(record) {
        store::update_space(&open.store, open.space.as_bytes(), |space| {
            space.seen = *record.as_bytes();
        })?;
    }
    Ok(())
}

async fn adopt(
    store: Arc<SqlStore>,
    identity: Arc<SpaceIdentity>,
    offer: SpaceOffer,
    admin_work: Option<StoredSpaceAdminWork>,
) -> Result<SpaceReplica> {
    let SpaceOffer { keys, mut records } = offer;
    let role =
        keys.role_of(identity.device_id()).ok_or_else(|| refuse(RelaySpaceError::NotAdmitted))?;
    records.retain(|(_, row)| {
        accepted_record(row).is_some_and(|record| keys.holds(RecordId::of(record)))
    });
    let space = keys.space();
    let head = *keys.head().as_bytes();
    let genesis = *keys.genesis().as_bytes();
    let stored =
        StoredSpace { genesis, head, seen: head, role, admin_work, unanswered_cuts: Vec::new() };
    let target = Arc::clone(&store);
    run_blocking(OPERATION, move || {
        store::adopt_space(&target, space.as_bytes(), &stored, &records)
    })
    .await?;
    SpaceReplica::open(store, identity, space).await
}

async fn logged_records(
    space: SpaceId,
    log: &mut dyn SpaceLog,
) -> Result<Vec<(u64, StoredSpaceEntry)>> {
    let seen_at = timestamp()?;
    let mut records = Vec::new();
    let mut read = BTreeSet::new();
    for (seq, hash) in list_log(space, log, 0).await? {
        if !read.insert(hash) {
            continue;
        }
        let record = log.get(space, hash).await?;
        if let Ok(EntryHeader::Record { author }) = SpaceEntry::header(&record, space)
            && record.len() <= store::MAX_EPOCH_RECORD_BYTES
        {
            let row = StoredSpaceEntry {
                hash,
                size: u64::try_from(record.len()).map_err(|_| refuse(RelaySpaceError::TooLarge))?,
                kind: StoredSpaceEntryKind::Epoch { record },
                document: None,
                author: *author.as_bytes(),
                spans: Vec::new(),
                seen_at,
                state: StoredSpaceEntryState::Merged,
            };
            records.push((seq, row));
        }
    }
    Ok(records)
}

fn removal_change(open: &OpenSpace, removal: Removal) -> Result<StoredSpaceChange> {
    let own = open.identity.device_id();
    let (change, removes_own) = match removal {
        Removal::Device(device) => {
            (StoredSpaceChange::RemoveDevice(*device.as_bytes()), device == own)
        }
        Removal::MemberOf(device) => {
            let member = open
                .keys
                .member_of(device)
                .ok_or_else(|| refuse(RelaySpaceError::UnknownDevice))?;
            (StoredSpaceChange::RemoveMember(member), open.keys.member_of(own) == Some(member))
        }
    };
    if removes_own { Err(refuse(RelaySpaceError::OwnDevice)) } else { Ok(change) }
}

fn stored(open: &OpenSpace) -> Result<StoredSpace> {
    store::get_space(&open.store, open.space.as_bytes())?
        .map(|record| record.space)
        .ok_or_else(|| refuse(RelaySpaceError::NotStored))
}

fn replace_work(
    open: &OpenSpace,
    held: Option<&StoredSpaceAdminWork>,
    next: Option<StoredSpaceAdminWork>,
) -> Result<()> {
    let mut replaced = false;
    store::update_space(&open.store, open.space.as_bytes(), |space| {
        replaced = space.admin_work.as_ref() == held;
        if replaced {
            space.admin_work.clone_from(&next);
        }
    })?;
    if replaced { Ok(()) } else { Err(refuse(RelaySpaceError::Interrupted)) }
}

fn is_recorded(open: &OpenSpace, work: &StoredSpaceAdminWork) -> Result<bool> {
    match &work.record {
        Some(record) => open.recorded(RecordId::of(record)),
        None => Ok(false),
    }
}

fn pending_cuts(open: &OpenSpace) -> Result<Option<Vec<Cut>>> {
    let Some(work) = stored(open)?.admin_work else {
        return Ok(None);
    };
    let recorded = is_recorded(open, &work)?;
    Ok(Some(cuts_of(open, &work.changes, recorded)))
}

fn cuts_of(open: &OpenSpace, changes: &[StoredSpaceChange], recorded: bool) -> Vec<Cut> {
    let gone = |device: &DeviceId| !recorded || open.keys.role_of(*device).is_none();
    let cut = |change: &StoredSpaceChange| match change {
        StoredSpaceChange::RemoveDevice(device) => {
            Some(DeviceId::from_bytes(*device)).filter(gone).map(AccessCut::Device)
        }
        StoredSpaceChange::RemoveMember(member) => {
            let devices: Vec<DeviceId> =
                open.keys.devices_of(*member).into_iter().filter(gone).collect();
            Some(devices).filter(|devices| !devices.is_empty()).map(AccessCut::Member)
        }
        StoredSpaceChange::Admit { .. } | StoredSpaceChange::Recovery(_) => None,
    };
    changes.iter().map(|change| (change.clone(), cut(change))).collect()
}

fn next_record(open: &OpenSpace) -> Result<Option<Vec<u8>>> {
    let Some(work) = stored(open)?.admin_work else {
        return Ok(None);
    };
    if let Some(record) = &work.record {
        let id = RecordId::of(record);
        if open.recorded(id)? {
            return Ok(None);
        }
        if id == open.keys.head() || open.keys.extends_head(record)? {
            return Ok(Some(record.clone()));
        }
    }
    let record = match propose(open, &work.changes) {
        Ok(record) => record,
        Err(error) => {
            if is_final(&error) {
                replace_work(open, Some(&work), None)?;
            }
            return Err(error);
        }
    };
    let next = StoredSpaceAdminWork { record: Some(record.clone()), ..work.clone() };
    replace_work(open, Some(&work), Some(next))?;
    Ok(Some(record))
}

fn is_final(error: &Error) -> bool {
    match error {
        Error::RelaySpace { reason } => {
            !matches!(reason, RelaySpaceError::RandomUnavailable | RelaySpaceError::CryptoFailed)
        }
        _ => false,
    }
}

fn propose(open: &OpenSpace, changes: &[StoredSpaceChange]) -> Result<Vec<u8>> {
    let codes = changes
        .iter()
        .filter_map(|change| match change {
            StoredSpaceChange::Admit { device_code, .. }
            | StoredSpaceChange::Recovery(Some((device_code, _))) => {
                Some(DeviceCode::decode(device_code))
            }
            _ => None,
        })
        .collect::<Result<Vec<_>>>()?;
    let mut codes = codes.iter();
    let mut code = || codes.next().ok_or_else(|| refuse(RelaySpaceError::Malformed));
    let changes = changes
        .iter()
        .map(|change| {
            Ok(match change {
                StoredSpaceChange::Admit { seat, pasted_at, .. } => SpaceChange::Admit {
                    code: code()?,
                    seat: match seat {
                        StoredSpaceSeat::Owner => Seat::Owner,
                        StoredSpaceSeat::NewMember => Seat::NewMember,
                        StoredSpaceSeat::SameMemberAs(device) => {
                            Seat::SameMemberAs(DeviceId::from_bytes(*device))
                        }
                    },
                    pasted_at: RecordId::from_bytes(*pasted_at),
                },
                StoredSpaceChange::RemoveDevice(device) => {
                    SpaceChange::RemoveDevice(DeviceId::from_bytes(*device))
                }
                StoredSpaceChange::RemoveMember(member) => SpaceChange::RemoveMember(*member),
                StoredSpaceChange::Recovery(pasted) => SpaceChange::Recovery(match pasted {
                    Some((_, pasted_at)) => Some((code()?, RecordId::from_bytes(*pasted_at))),
                    None => None,
                }),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    open.keys.propose(&open.identity, &changes)
}

fn finish(
    open: &OpenSpace,
    tried: &[StoredSpaceChange],
    unanswered: &[StoredSpaceChange],
) -> Result<Vec<AccessCut>> {
    let work = stored(open)?.admin_work;
    if let Some(work) = &work {
        let recorded = is_recorded(open, work)?;
        drop_trust(open, cuts_of(open, &work.changes, recorded))?;
        if !recorded {
            return Ok(Vec::new());
        }
    }
    let mut dropped = Vec::new();
    store::update_space(&open.store, open.space.as_bytes(), |space| {
        if space.admin_work == work {
            space.admin_work = None;
        }
        space.unanswered_cuts.retain(|cut| !tried.contains(cut));
        for cut in unanswered {
            if !space.unanswered_cuts.contains(cut) {
                space.unanswered_cuts.push(cut.clone());
            }
        }
        let excess = space.unanswered_cuts.len().saturating_sub(store::MAX_UNANSWERED_CUTS);
        dropped = space.unanswered_cuts.drain(..excess).collect();
    })?;
    Ok(cuts_of(open, &dropped, true).into_iter().filter_map(|(_, access)| access).collect())
}

fn linked_repositories(open: &OpenSpace) -> Result<Vec<String>> {
    Ok(store::list_space_links(&open.store)?
        .into_iter()
        .filter(|(_, link)| link.space == *open.space.as_bytes())
        .map(|(repository, _)| repository)
        .collect())
}

fn trusted_after_removal(open: &OpenSpace) -> Result<Vec<SpaceDevice>> {
    let mut trusted = BTreeSet::new();
    for repository in linked_repositories(open)? {
        trusted.extend(store::list_trusted_devices(&open.store, &repository)?);
    }
    let admitted: BTreeSet<String> =
        open.keys.status().devices.into_iter().map(|device| device.device_id).collect();
    let removed: BTreeMap<String, SpaceDevice> = open
        .keys
        .changes_since(open.keys.genesis())
        .into_iter()
        .flat_map(|change| change.removed)
        .filter(|device| !admitted.contains(&device.device_id))
        .filter(|device| trusted.contains(&device.device_id))
        .map(|device| (device.device_id.clone(), device))
        .collect();
    Ok(removed.into_values().collect())
}

pub async fn removed_trusted(replica: &mut SpaceReplica) -> Result<Vec<SpaceDevice>> {
    replica.run(|open| trusted_after_removal(open)).await
}

pub async fn drop_removed_trust(replica: &mut SpaceReplica, device: DeviceId) -> Result<()> {
    replica
        .run(move |open| {
            let hex = device.to_hex();
            if !trusted_after_removal(open)?.iter().any(|removed| removed.device_id == hex) {
                return Err(refuse(RelaySpaceError::NoTrustToDrop));
            }
            for repository in linked_repositories(open)? {
                store::untrust_device(&open.store, &repository, &hex)?;
            }
            Ok(())
        })
        .await
}

fn drop_trust(open: &OpenSpace, cuts: Vec<Cut>) -> Result<()> {
    let removed: HashSet<DeviceId> = cuts
        .into_iter()
        .filter_map(|(_, access)| access)
        .flat_map(|access| match access {
            AccessCut::Device(device) => vec![device],
            AccessCut::Member(devices) => devices,
        })
        .collect();
    for repository in linked_repositories(open)? {
        for device in &removed {
            store::untrust_device(&open.store, &repository, &device.to_hex())?;
        }
    }
    Ok(())
}
