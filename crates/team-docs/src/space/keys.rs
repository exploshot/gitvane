use std::collections::{BTreeMap, HashSet};

use serde::Serialize;
use shared_errors::{RelaySpaceError, Result};
use shared_types::{SpaceDevice, SpaceRole, SpaceStatus};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::SpaceId;
use super::code::{DeviceCode, validate_label};
use super::envelope::{Draft, ENTRY_DOMAIN, EntryKind, Envelope};
use super::record::{
    KeyUse, MAX_SPACE_DEVICES, Member, MemberId, NONCE_BYTES, Place, RecordClear, RecordId, Slot,
    derived,
};
use super::secret::{Secret, SpaceIdentity, random, random_secret};
use super::wire::{Reader, malformed, push_text, refuse};
use crate::identity::{DeviceId, KEY_BYTES, device_hex, encode_hex};

const NO_PREVIOUS: [u8; KEY_BYTES] = [0; KEY_BYTES];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acceptance {
    Advanced,
    Unchanged,
}

#[derive(Debug, Clone, Copy)]
pub enum Seat {
    Owner,
    NewMember,
    SameMemberAs(DeviceId),
}

#[derive(Clone, Copy)]
pub enum SpaceChange<'a> {
    Admit { code: &'a DeviceCode, seat: Seat, pasted_at: RecordId },
    RemoveDevice(DeviceId),
    RemoveMember(MemberId),
    Recovery(Option<(&'a DeviceCode, RecordId)>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordChange {
    pub record: RecordId,
    #[serde(serialize_with = "device_hex")]
    pub signer: DeviceId,
    pub signed_by_recovery: bool,
    pub recovery_changed: bool,
    pub removed: Vec<SpaceDevice>,
}

struct Epoch {
    record: RecordId,
    number: u64,
    signer: DeviceId,
    members: Vec<Member>,
    key: Secret,
}

impl Epoch {
    fn member(&self, device: DeviceId) -> Option<&Member> {
        self.members.iter().find(|member| member.device == device)
    }

    fn recovery(&self) -> Option<DeviceId> {
        let recovery = |member: &&Member| member.role == SpaceRole::Recovery;
        self.members.iter().find(recovery).map(|member| member.device)
    }

    fn is_recovery(&self, device: DeviceId) -> bool {
        self.recovery() == Some(device)
    }

    fn require_admin(&self, device: DeviceId) -> Result<&Member> {
        self.member(device)
            .filter(|member| member.role.is_admin())
            .ok_or_else(|| refuse(RelaySpaceError::NotAdmin))
    }
}

fn spend(
    spent: &mut HashSet<[u8; NONCE_BYTES]>,
    parent: Option<&Epoch>,
    next: &Epoch,
) -> Result<()> {
    let mut listed = HashSet::new();
    for member in &next.members {
        let carried = parent.is_some_and(|parent| {
            parent.members.iter().any(|known| known.admitted_as(member.device, member.nonce))
        });
        if !listed.insert(member.nonce) || (!carried && spent.contains(&member.nonce)) {
            return Err(refuse(RelaySpaceError::AdmissionSpent));
        }
    }
    spent.extend(listed);
    Ok(())
}

struct Record<'a> {
    id: RecordId,
    envelope: Envelope<'a>,
    clear: RecordClear,
}

impl<'a> Record<'a> {
    fn parse(bytes: &'a [u8], space: SpaceId) -> Result<Self> {
        let envelope = Envelope::parse(bytes, space, ENTRY_DOMAIN)?;
        if envelope.kind != EntryKind::Epoch {
            return Err(malformed());
        }
        let clear = RecordClear::decode(envelope.clear)?;
        Ok(Self { id: RecordId::of(bytes), envelope, clear })
    }

    fn own_key(&self, space: SpaceId, identity: &SpaceIdentity) -> Result<Option<Secret>> {
        let Some(slot) =
            self.clear.slots.iter().find(|slot| slot.member.device == identity.device_id())
        else {
            return Ok(None);
        };
        if slot.member.kem != *identity.kem_public() {
            return Err(refuse(RelaySpaceError::SlotRefused));
        }
        let place = Place { space, epoch: self.clear.epoch, previous: self.envelope.link };
        slot.unwrap_key(&place, identity).map(Some)
    }

    fn open(&self, space: SpaceId, key: Secret) -> Result<(Epoch, Option<Secret>)> {
        let number = self.clear.epoch;
        let commitment = derived(&key, KeyUse::Commit, space, number)?;
        if !bool::from(commitment.as_slice().ct_eq(&self.clear.commitment)) {
            return Err(refuse(RelaySpaceError::SlotRefused));
        }
        let body = self.envelope.open(&derived(&key, KeyUse::Record, space, number)?)?;
        let mut reader = Reader::new(&body);
        let previous = if number == 0 { None } else { Some(Zeroizing::new(reader.array()?)) };
        let mut members = Vec::with_capacity(self.clear.slots.len());
        for slot in &self.clear.slots {
            let label = reader.text(usize::from(u16::MAX))?;
            validate_label(label)?;
            members.push(Member { label: label.to_owned(), ..slot.member.clone() });
        }
        reader.finish()?;
        let signer = self.envelope.author;
        Ok((Epoch { record: self.id, number, signer, members, key }, previous))
    }

    fn lists_admin(&self, device: DeviceId) -> bool {
        self.clear
            .slots
            .iter()
            .any(|slot| slot.member.device == device && slot.member.role.is_admin())
    }

    fn require_genesis(&self) -> Result<()> {
        if self.envelope.link != NO_PREVIOUS {
            return Err(refuse(RelaySpaceError::BrokenChain));
        }
        if self.lists_admin(self.envelope.author) {
            Ok(())
        } else {
            Err(refuse(RelaySpaceError::NotAdmin))
        }
    }
}

fn seal_record(
    place: &Place,
    identity: &SpaceIdentity,
    previous: Option<&Secret>,
    members: &[Member],
) -> Result<Vec<u8>> {
    let key = random_secret()?;
    let commitment = *derived(&key, KeyUse::Commit, place.space, place.epoch)?;
    let slots =
        members.iter().map(|member| Slot::wrap(place, &key, member)).collect::<Result<Vec<_>>>()?;
    let clear = RecordClear { epoch: place.epoch, commitment, slots }.encode()?;
    let labels: usize = members.iter().map(|member| 2 + member.label.len()).sum();
    let mut body = Zeroizing::new(Vec::with_capacity(KEY_BYTES + labels));
    if let Some(previous) = previous {
        body.extend_from_slice(previous.as_slice());
    }
    for member in members {
        push_text(&mut body, &member.label)?;
    }
    Draft {
        domain: ENTRY_DOMAIN,
        kind: EntryKind::Epoch,
        space: place.space,
        link: place.previous,
        clear: &clear,
        plaintext: &body,
    }
    .seal(identity.signing(), &derived(&key, KeyUse::Record, place.space, place.epoch)?)
}

pub struct SpaceKeys {
    space: SpaceId,
    genesis: RecordId,
    earlier: Vec<Epoch>,
    spent: HashSet<[u8; NONCE_BYTES]>,
    head: Epoch,
}

impl SpaceKeys {
    pub fn create(
        space: SpaceId,
        identity: &SpaceIdentity,
        label: &str,
    ) -> Result<(Self, Vec<u8>)> {
        validate_label(label)?;
        let owner = Member {
            device: identity.device_id(),
            member: random()?,
            role: SpaceRole::Admin,
            kem: *identity.kem_public(),
            nonce: random()?,
            label: label.to_owned(),
        };
        let place = Place { space, epoch: 0, previous: NO_PREVIOUS };
        let record = seal_record(&place, identity, None, &[owner])?;
        let keys = Self::pinned(space, RecordId::of(&record), identity, [record.as_slice()])?;
        Ok((keys, record))
    }

    pub fn pinned<'a>(
        space: SpaceId,
        pin: RecordId,
        identity: &SpaceIdentity,
        records: impl IntoIterator<Item = &'a [u8]>,
    ) -> Result<Self> {
        let known: Vec<(RecordId, &[u8])> =
            records.into_iter().map(|bytes| (RecordId::of(bytes), bytes)).collect();
        let find = |wanted: RecordId| {
            known
                .iter()
                .find(|(id, _)| *id == wanted)
                .map(|&(_, bytes)| Record::parse(bytes, space))
        };
        let mut record = find(pin).ok_or_else(|| refuse(RelaySpaceError::UnknownEpoch))??;
        let key =
            record.own_key(space, identity)?.ok_or_else(|| refuse(RelaySpaceError::NotAdmitted))?;
        let (head, mut previous) = record.open(space, key)?;
        let mut earlier: Vec<Epoch> = Vec::new();
        let mut child = head.number;
        while let Some(key) = previous {
            let parent_id = RecordId::from_bytes(record.envelope.link);
            let parent = find(parent_id).ok_or_else(|| refuse(RelaySpaceError::BrokenChain))??;
            let (epoch, older) = parent.open(space, key)?;
            if epoch.number.checked_add(1) != Some(child) {
                return Err(refuse(RelaySpaceError::BrokenChain));
            }
            epoch.require_admin(record.envelope.author)?;
            child = epoch.number;
            earlier.push(epoch);
            record = parent;
            previous = older;
        }
        record.require_genesis()?;
        earlier.reverse();
        let mut spent = HashSet::new();
        let mut parent = None;
        for epoch in earlier.iter().chain([&head]) {
            spend(&mut spent, parent, epoch)?;
            parent = Some(epoch);
        }
        Ok(Self { space, genesis: record.id, earlier, spent, head })
    }

    pub fn followed(
        space: SpaceId,
        identity: &SpaceIdentity,
        pin: RecordId,
        log: &[&[u8]],
    ) -> Result<Self> {
        let known: Vec<Record<'_>> =
            log.iter().flat_map(|bytes| Record::parse(bytes, space)).collect();
        let mut head = known
            .iter()
            .find(|record| record.id == pin)
            .ok_or_else(|| refuse(RelaySpaceError::UnknownEpoch))?;
        while let Some(child) = known.iter().find(|child| {
            child.envelope.link == *head.id.as_bytes()
                && Some(child.clear.epoch) == head.clear.epoch.checked_add(1)
                && head.lists_admin(child.envelope.author)
        }) {
            head = child;
        }
        Self::pinned(space, head.id, identity, log.iter().copied())
    }

    pub fn accept(&mut self, identity: &SpaceIdentity, bytes: &[u8]) -> Result<Acceptance> {
        let record = Record::parse(bytes, self.space)?;
        if self.epoch(record.id).is_some() {
            return Ok(Acceptance::Unchanged);
        }
        let parent = self
            .epoch(RecordId::from_bytes(record.envelope.link))
            .ok_or_else(|| refuse(RelaySpaceError::BrokenChain))?;
        parent.require_admin(record.envelope.author)?;
        if parent.record != self.head.record {
            return Err(refuse(RelaySpaceError::ForeignBranch));
        }
        if self.head.number.checked_add(1) != Some(record.clear.epoch) {
            return Err(refuse(RelaySpaceError::BrokenChain));
        }
        let key = record
            .own_key(self.space, identity)?
            .ok_or_else(|| refuse(RelaySpaceError::DeviceRemoved))?;
        let (next, previous) = record.open(self.space, key)?;
        let chained = previous.is_some_and(|previous| {
            bool::from(previous.as_slice().ct_eq(self.head.key.as_slice()))
        });
        if !chained {
            return Err(refuse(RelaySpaceError::Unauthentic));
        }
        spend(&mut self.spent, Some(&self.head), &next)?;
        self.earlier.push(std::mem::replace(&mut self.head, next));
        Ok(Acceptance::Advanced)
    }

    pub fn propose(
        &self,
        identity: &SpaceIdentity,
        changes: &[SpaceChange<'_>],
    ) -> Result<Vec<u8>> {
        let signer = self.head.require_admin(identity.device_id())?.member;
        let mut members = self.head.members.clone();
        let history: Vec<&Epoch> = self.earlier.iter().chain([&self.head]).collect();
        for change in changes {
            apply(&mut members, &history, &self.spent, signer, *change)?;
        }
        if !members.iter().any(|member| member.role == SpaceRole::Admin) {
            return Err(refuse(RelaySpaceError::NoAdminLeft));
        }
        if members.len() > MAX_SPACE_DEVICES {
            return Err(refuse(RelaySpaceError::DeviceLimit));
        }
        let epoch =
            self.head.number.checked_add(1).ok_or_else(|| refuse(RelaySpaceError::BrokenChain))?;
        let place = Place { space: self.space, epoch, previous: *self.head.record.as_bytes() };
        seal_record(&place, identity, Some(&self.head.key), &members)
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn head(&self) -> RecordId {
        self.head.record
    }

    pub fn epoch_number(&self) -> u64 {
        self.head.number
    }

    pub fn genesis(&self) -> RecordId {
        self.genesis
    }

    pub fn head_signer(&self) -> DeviceId {
        self.head.signer
    }

    pub fn holds(&self, record: RecordId) -> bool {
        self.epoch(record).is_some()
    }

    pub fn extends_head(&self, record: &[u8]) -> Result<bool> {
        let record = Record::parse(record, self.space)?;
        Ok(record.envelope.link == *self.head.record.as_bytes())
    }

    pub fn member_of(&self, device: DeviceId) -> Option<MemberId> {
        self.head.member(device).map(|member| member.member)
    }

    pub fn changes_since(&self, seen: RecordId) -> Vec<RecordChange> {
        self.steps()
            .skip_while(|(before, _)| before.record != seen)
            .map(|(before, after)| RecordChange {
                record: after.record,
                signer: after.signer,
                signed_by_recovery: before.is_recovery(after.signer),
                recovery_changed: before.recovery() != after.recovery(),
                removed: before
                    .members
                    .iter()
                    .filter(|member| after.member(member.device).is_none())
                    .map(Member::listed)
                    .collect(),
            })
            .collect()
    }

    pub fn recovery_spent(&self) -> bool {
        self.steps().fold(false, |spent, (before, after)| {
            before.recovery() == after.recovery() && (spent || before.is_recovery(after.signer))
        })
    }

    fn steps(&self) -> impl Iterator<Item = (&Epoch, &Epoch)> {
        let chain = self.earlier.iter().chain([&self.head]);
        chain.clone().zip(chain.skip(1))
    }

    pub fn devices_of(&self, member: MemberId) -> HashSet<DeviceId> {
        self.earlier
            .iter()
            .chain([&self.head])
            .flat_map(|epoch| &epoch.members)
            .filter(|known| known.member == member)
            .map(|known| known.device)
            .filter(|device| self.member_of(*device).is_none_or(|now| now == member))
            .collect()
    }

    pub fn present_devices(&self) -> impl Iterator<Item = (DeviceId, &str)> {
        let members = self.head.members.iter();
        members
            .filter(|member| member.role != SpaceRole::Recovery)
            .map(|member| (member.device, member.label.as_str()))
    }

    pub fn role_of(&self, device: DeviceId) -> Option<SpaceRole> {
        self.head.member(device).map(|member| member.role)
    }

    pub fn past_and_present_devices(&self) -> impl Iterator<Item = DeviceId> + '_ {
        self.earlier
            .iter()
            .chain([&self.head])
            .flat_map(|epoch| &epoch.members)
            .map(|member| member.device)
    }

    pub fn was_admin(&self, device: DeviceId) -> bool {
        self.earlier
            .iter()
            .chain([&self.head])
            .filter_map(|epoch| epoch.member(device))
            .any(|member| member.role.is_admin())
    }

    fn removed_members(&self) -> Vec<SpaceDevice> {
        let present: HashSet<MemberId> =
            self.head.members.iter().map(|member| member.member).collect();
        let gone: BTreeMap<String, SpaceDevice> = self
            .earlier
            .iter()
            .flat_map(|epoch| &epoch.members)
            .filter(|known| known.role != SpaceRole::Recovery)
            .filter(|known| !present.contains(&known.member))
            .filter(|known| self.head.member(known.device).is_none())
            .map(|known| (known.device.to_hex(), known.listed()))
            .collect();
        gone.into_values().collect()
    }

    pub fn status(&self) -> SpaceStatus {
        let devices = self.head.members.iter().map(Member::listed).collect();
        SpaceStatus {
            space_id: encode_hex(self.space.as_bytes()),
            epoch: self.head.number,
            record: encode_hex(self.head.record.as_bytes()),
            devices,
            removed_members: self.removed_members(),
        }
    }

    pub(crate) fn role_at(&self, record: RecordId, device: DeviceId) -> Result<SpaceRole> {
        let linked = self.epoch(record).ok_or_else(|| refuse(RelaySpaceError::UnknownEpoch))?;
        let unknown = || refuse(RelaySpaceError::UnknownAuthor);
        let then = linked.member(device).ok_or_else(unknown)?.role;
        let now = self.head.member(device).ok_or_else(unknown)?.role;
        Ok(if then.is_admin() && now.is_admin() { now } else { SpaceRole::Writer })
    }

    pub(crate) fn key_at(&self, record: RecordId, usage: KeyUse) -> Result<Secret> {
        let epoch = self.epoch(record).ok_or_else(|| refuse(RelaySpaceError::UnknownEpoch))?;
        derived(&epoch.key, usage, self.space, epoch.number)
    }

    fn epoch(&self, record: RecordId) -> Option<&Epoch> {
        std::iter::once(&self.head).chain(&self.earlier).find(|epoch| epoch.record == record)
    }
}

fn apply(
    members: &mut Vec<Member>,
    history: &[&Epoch],
    spent: &HashSet<[u8; NONCE_BYTES]>,
    signer: MemberId,
    change: SpaceChange<'_>,
) -> Result<()> {
    let unknown = || refuse(RelaySpaceError::UnknownDevice);
    match change {
        SpaceChange::Admit { code, seat, pasted_at } => {
            require_not_removed_since(history, pasted_at, code.device())?;
            let (member, role) = match seat {
                Seat::Owner => (signer, SpaceRole::Admin),
                Seat::NewMember => (random()?, SpaceRole::Writer),
                Seat::SameMemberAs(device) => {
                    let same =
                        members.iter().find(|known| known.device == device).ok_or_else(unknown)?;
                    let role =
                        if same.role.is_admin() { SpaceRole::Admin } else { SpaceRole::Writer };
                    (same.member, role)
                }
            };
            let moved =
                members.iter().any(|known| known.device == code.device() && known.member != member);
            if moved && !matches!(seat, Seat::NewMember) {
                return Err(refuse(RelaySpaceError::DuplicateDevice));
            }
            add(members, spent, code, member, role)
        }
        SpaceChange::RemoveDevice(device) => {
            members.retain(|known| known.device != device);
            Ok(())
        }
        SpaceChange::RemoveMember(member) => {
            members.retain(|known| known.member != member);
            Ok(())
        }
        SpaceChange::Recovery(pasted) => {
            members.retain(|known| {
                known.role != SpaceRole::Recovery
                    || pasted
                        .is_some_and(|(code, _)| known.admitted_as(code.device(), code.nonce()))
            });
            match pasted {
                Some((code, pasted_at)) => {
                    require_not_removed_since(history, pasted_at, code.device())?;
                    add(members, spent, code, signer, SpaceRole::Recovery)
                }
                None => Ok(()),
            }
        }
    }
}

fn require_not_removed_since(
    history: &[&Epoch],
    pasted_at: RecordId,
    device: DeviceId,
) -> Result<()> {
    let start = history
        .iter()
        .position(|epoch| epoch.record == pasted_at)
        .ok_or_else(|| refuse(RelaySpaceError::UnknownEpoch))?;
    let mut since = history.iter().skip(start).peekable();
    while let Some(before) = since.next() {
        let removed = since.peek().is_some_and(|after| after.member(device).is_none());
        if removed && before.member(device).is_some() {
            return Err(refuse(RelaySpaceError::AdmissionSpent));
        }
    }
    Ok(())
}

fn add(
    members: &mut Vec<Member>,
    spent: &HashSet<[u8; NONCE_BYTES]>,
    code: &DeviceCode,
    member: MemberId,
    role: SpaceRole,
) -> Result<()> {
    if let Some(known) = members.iter().find(|known| known.device == code.device()) {
        let same_seat = known.nonce == code.nonce() && known.role == role;
        return if same_seat { Ok(()) } else { Err(refuse(RelaySpaceError::DuplicateDevice)) };
    }
    if spent.contains(&code.nonce()) {
        return Err(refuse(RelaySpaceError::AdmissionSpent));
    }
    members.push(Member {
        device: code.device(),
        member,
        role,
        kem: *code.kem_public(),
        nonce: code.nonce(),
        label: code.label().to_owned(),
    });
    Ok(())
}
