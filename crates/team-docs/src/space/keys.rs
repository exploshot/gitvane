use shared_errors::{RelaySpaceError, Result};
use shared_types::{SpaceDevice, SpaceRole, SpaceStatus};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::SpaceId;
use super::code::{AdmissionCode, DeviceCode, validate_label};
use super::envelope::{Draft, EntryKind, Envelope};
use super::record::{
    KeyUse, MAX_SPACE_DEVICES, MemberId, Place, RecordClear, RecordId, Slot, derived,
};
use super::secret::{Secret, SpaceIdentity, random, random_secret};
use super::wire::{Reader, malformed, push_hex, push_short, refuse};
use crate::identity::{DeviceId, KEY_BYTES};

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
    Admit { code: &'a DeviceCode, seat: Seat },
    RemoveDevice(DeviceId),
    RemoveMember(MemberId),
    Recovery(Option<&'a DeviceCode>),
}

#[derive(Clone)]
struct Member {
    device: DeviceId,
    member: MemberId,
    role: SpaceRole,
    kem: [u8; KEY_BYTES],
    label: String,
}

struct Epoch {
    record: RecordId,
    number: u64,
    members: Vec<Member>,
    key: Secret,
}

impl Epoch {
    fn member(&self, device: DeviceId) -> Option<&Member> {
        self.members.iter().find(|member| member.device == device)
    }

    fn require_admin(&self, device: DeviceId) -> Result<&Member> {
        self.member(device)
            .filter(|member| member.role.is_admin())
            .ok_or_else(|| refuse(RelaySpaceError::NotAdmin))
    }
}

struct Record<'a> {
    id: RecordId,
    envelope: Envelope<'a>,
    clear: RecordClear,
}

impl<'a> Record<'a> {
    fn parse(bytes: &'a [u8], space: SpaceId) -> Result<Self> {
        let envelope = Envelope::parse(bytes, space)?;
        if envelope.kind != EntryKind::Epoch {
            return Err(malformed());
        }
        envelope.verify_signature()?;
        let clear = RecordClear::decode(envelope.clear)?;
        Ok(Self { id: RecordId::of(bytes), envelope, clear })
    }

    fn own_key(&self, space: SpaceId, identity: &SpaceIdentity) -> Result<Option<Secret>> {
        let Some(slot) = self.clear.slots.iter().find(|slot| slot.device == identity.device_id())
        else {
            return Ok(None);
        };
        if slot.kem != *identity.kem_public() {
            return Err(refuse(RelaySpaceError::NotAdmitted));
        }
        let place = Place { space, epoch: self.clear.epoch, previous: self.envelope.link };
        slot.unwrap_key(&place, identity).map(Some)
    }

    fn open(&self, space: SpaceId, key: Secret) -> Result<(Epoch, Option<Secret>)> {
        let number = self.clear.epoch;
        let commitment = derived(&key, KeyUse::Commit, space, number)?;
        if !bool::from(commitment.as_slice().ct_eq(&self.clear.commitment)) {
            return Err(refuse(RelaySpaceError::Unauthentic));
        }
        let body = self.envelope.open(&derived(&key, KeyUse::Record, space, number)?)?;
        let mut reader = Reader::new(&body);
        let previous = if number == 0 { None } else { Some(Zeroizing::new(reader.array()?)) };
        let mut members = Vec::with_capacity(self.clear.slots.len());
        for slot in &self.clear.slots {
            let length = usize::from(reader.byte()?);
            let label = reader.text(length, usize::from(u8::MAX))?;
            validate_label(label)?;
            members.push(Member {
                device: slot.device,
                member: slot.member,
                role: slot.role,
                kem: slot.kem,
                label: label.to_owned(),
            });
        }
        reader.finish()?;
        Ok((Epoch { record: self.id, number, members, key }, previous))
    }

    fn require_genesis(&self, epoch: &Epoch) -> Result<()> {
        if self.envelope.link != NO_PREVIOUS || epoch.number != 0 {
            return Err(refuse(RelaySpaceError::BrokenChain));
        }
        epoch.require_admin(self.envelope.author).map(|_| ())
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
    let slots = members
        .iter()
        .map(|member| {
            Slot::wrap(place, &key, member.device, member.member, member.kem, member.role)
        })
        .collect::<Result<Vec<_>>>()?;
    let clear = RecordClear { epoch: place.epoch, commitment, slots }.encode()?;
    let mut body = Zeroizing::new(Vec::new());
    if let Some(previous) = previous {
        body.extend_from_slice(previous.as_slice());
    }
    for member in members {
        push_short(&mut body, &member.label)?;
    }
    Draft {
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
    earlier: Vec<Epoch>,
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
            label: label.to_owned(),
        };
        let place = Place { space, epoch: 0, previous: NO_PREVIOUS };
        let record = seal_record(&place, identity, None, &[owner])?;
        let keys = Self::pinned(space, RecordId::of(&record), identity, [record.as_slice()])?;
        Ok((keys, record))
    }

    pub fn join<'a>(
        admission: &AdmissionCode,
        identity: &SpaceIdentity,
        records: impl IntoIterator<Item = &'a [u8]>,
    ) -> Result<Self> {
        Self::pinned(admission.space(), admission.record(), identity, records)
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
        while let Some(key) = previous {
            let parent_id = RecordId::from_bytes(record.envelope.link);
            let parent = find(parent_id).ok_or_else(|| refuse(RelaySpaceError::BrokenChain))??;
            let (epoch, older) = parent.open(space, key)?;
            let child = earlier.last().into_iter().chain([&head]).map(|known| known.number).next();
            if epoch.number.checked_add(1) != child {
                return Err(refuse(RelaySpaceError::BrokenChain));
            }
            epoch.require_admin(record.envelope.author)?;
            earlier.push(epoch);
            record = parent;
            previous = older;
        }
        for oldest in earlier.last().into_iter().chain([&head]).take(1) {
            record.require_genesis(oldest)?;
        }
        earlier.reverse();
        Ok(Self { space, earlier, head })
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
        for change in changes {
            apply(&mut members, signer, *change)?;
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

    pub fn devices(&self) -> Vec<SpaceDevice> {
        self.head
            .members
            .iter()
            .map(|member| {
                let mut member_id = String::new();
                push_hex(&mut member_id, &member.member);
                SpaceDevice {
                    device_id: member.device.to_hex(),
                    member_id,
                    role: member.role,
                    label: member.label.clone(),
                }
            })
            .collect()
    }

    pub fn status(&self) -> SpaceStatus {
        let mut space_id = String::new();
        push_hex(&mut space_id, self.space.as_bytes());
        let mut record = String::new();
        push_hex(&mut record, self.head.record.as_bytes());
        SpaceStatus { space_id, epoch: self.head.number, record, devices: self.devices() }
    }

    pub(crate) fn role_at(&self, record: RecordId, device: DeviceId) -> Result<SpaceRole> {
        let linked = self.epoch(record).ok_or_else(|| refuse(RelaySpaceError::UnknownEpoch))?;
        let unknown = || refuse(RelaySpaceError::UnknownAuthor);
        let then = linked.member(device).ok_or_else(unknown)?.role;
        let now = self.head.member(device).ok_or_else(unknown)?.role;
        Ok(if then.is_admin() && now.is_admin() { now } else { SpaceRole::Writer })
    }

    pub(crate) fn update_key(&self, record: RecordId) -> Result<Secret> {
        let epoch = self.epoch(record).ok_or_else(|| refuse(RelaySpaceError::UnknownEpoch))?;
        derived(&epoch.key, KeyUse::Update, self.space, epoch.number)
    }

    fn epoch(&self, record: RecordId) -> Option<&Epoch> {
        std::iter::once(&self.head).chain(&self.earlier).find(|epoch| epoch.record == record)
    }
}

fn apply(members: &mut Vec<Member>, signer: MemberId, change: SpaceChange<'_>) -> Result<()> {
    let unknown = || refuse(RelaySpaceError::UnknownDevice);
    match change {
        SpaceChange::Admit { code, seat } => {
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
            add(members, code, member, role)
        }
        SpaceChange::RemoveDevice(device) => remove(members, |known| known.device == device),
        SpaceChange::RemoveMember(member) => remove(members, |known| known.member == member),
        SpaceChange::Recovery(code) => {
            members.retain(|known| known.role != SpaceRole::Recovery);
            match code {
                Some(code) => add(members, code, signer, SpaceRole::Recovery),
                None => Ok(()),
            }
        }
    }
}

fn add(
    members: &mut Vec<Member>,
    code: &DeviceCode,
    member: MemberId,
    role: SpaceRole,
) -> Result<()> {
    if members.iter().any(|known| known.device == code.device()) {
        return Err(refuse(RelaySpaceError::DuplicateDevice));
    }
    members.push(Member {
        device: code.device(),
        member,
        role,
        kem: *code.kem_public(),
        label: code.label().to_owned(),
    });
    Ok(())
}

fn remove(members: &mut Vec<Member>, gone: impl Fn(&Member) -> bool) -> Result<()> {
    let before = members.len();
    members.retain(|known| !gone(known));
    if members.len() == before {
        return Err(refuse(RelaySpaceError::UnknownDevice));
    }
    Ok(())
}
