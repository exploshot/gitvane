use crate::support::*;
use shared_errors::RelaySpaceError;
use team_docs::{Acceptance, RecordId, Seat, SpaceChange, SpaceKeys};

fn offered(seed: u8, record: &[u8]) -> shared_errors::Result<Acceptance> {
    keys_of(seed).accept(&identity(seed), record)
}

fn pinned(records: &[&[u8]], pin: &[u8]) -> shared_errors::Result<SpaceKeys> {
    let records = records.iter().copied();
    SpaceKeys::pinned(space(), RecordId::of(pin), &identity(OWNER), records)
}

fn faithful() -> Forged {
    child_of_genesis(vec![owner_slot(), writer_slot()])
}

fn refusal(forged: &Forged) -> RelaySpaceError {
    reason(offered(OWNER, &forged.record()))
}

#[test]
fn a_faithfully_built_record_is_accepted_by_both_devices() {
    let record = faithful().record();
    assert_eq!(offered(OWNER, &record).unwrap(), Acceptance::Advanced);
    assert_eq!(offered(WRITER, &record).unwrap(), Acceptance::Advanced);
}

#[test]
fn a_record_must_hand_on_the_previous_key() {
    let forged = Forged { previous: Some([0; 32]), ..faithful() };
    assert_eq!(refusal(&forged), RelaySpaceError::Unauthentic);
}

#[test]
fn a_record_may_not_skip_an_epoch_number() {
    let record = Forged { epoch: 2, ..faithful() }.record();
    assert_eq!(reason(offered(OWNER, &record)), RelaySpaceError::BrokenChain);
    let genesis = genesis();
    let joined = pinned(&[&genesis, &record], &record);
    assert_eq!(reason(joined), RelaySpaceError::BrokenChain);
}

#[test]
fn a_record_signed_by_a_writer_is_refused_when_joining() {
    let record = Forged { author: WRITER, ..faithful() }.record();
    let genesis = genesis();
    let joined = pinned(&[&genesis, &record], &record);
    assert_eq!(reason(joined), RelaySpaceError::NotAdmin);
}

#[test]
fn a_first_record_must_be_signed_by_its_own_admin() {
    let forged = Forged { epoch: 0, link: [0; 32], author: WRITER, previous: None, ..faithful() };
    let record = forged.record();
    let joined = pinned(&[&record], &record);
    assert_eq!(reason(joined), RelaySpaceError::NotAdmin);
}

#[test]
fn the_signer_of_the_pinned_record_is_the_one_who_signed_not_the_listed_admin() {
    let forged = Forged {
        epoch: 0,
        link: [0; 32],
        author: STRANGER,
        previous: None,
        slots: vec![owner_slot(), listed(STRANGER, 1, [7; 16])],
        ..faithful()
    };
    let record = forged.record();
    let joined = pinned(&[&record], &record).unwrap();
    assert_eq!(joined.head_signer(), device(STRANGER).device_id());
    let shown = joined.head_signer().fingerprint();
    assert_eq!(shown.len(), 32);
    assert_ne!(shown, device(OWNER).device_id().fingerprint());
}

#[test]
fn a_first_record_may_not_name_a_parent() {
    let forged = Forged { epoch: 0, link: [9; 32], previous: None, ..faithful() };
    let record = forged.record();
    let joined = pinned(&[&record], &record);
    assert_eq!(reason(joined), RelaySpaceError::BrokenChain);
}

#[test]
fn a_device_may_be_listed_only_once() {
    let twice = listed(WRITER, 0, [1; 16]);
    let forged = child_of_genesis(vec![owner_slot(), writer_slot(), twice]);
    assert_eq!(refusal(&forged), RelaySpaceError::DuplicateDevice);
}

#[test]
fn a_record_holds_at_most_128_devices() {
    let crowd = |count: u8| {
        let slots = (1..=count)
            .map(|seed| match seed {
                OWNER => owner_slot(),
                WRITER => writer_slot(),
                other => listed(other, 0, [other; 16]),
            })
            .collect();
        child_of_genesis(slots)
    };
    assert_eq!(refusal(&crowd(129)), RelaySpaceError::DeviceLimit);
    let mut keys = keys_of(OWNER);
    keys.accept(&identity(OWNER), &crowd(128).record()).unwrap();
    assert_eq!(keys.status().devices.len(), 128);
    let code = code_of(STRANGER);
    let change = SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at: keys.head() };
    let refused = keys.propose(&identity(OWNER), &[change]);
    assert_eq!(reason(refused), RelaySpaceError::DeviceLimit);
}

#[test]
fn a_slot_holding_another_key_is_caught_by_the_commitment() {
    let split = Listed { wrapped_key: Some([0x66; 32]), ..writer_slot() };
    let record = child_of_genesis(vec![owner_slot(), split]).record();
    assert_eq!(offered(OWNER, &record).unwrap(), Acceptance::Advanced);
    assert_eq!(reason(offered(WRITER, &record)), RelaySpaceError::SlotRefused);
}

#[test]
fn an_unusable_own_slot_is_told_apart_from_an_invalid_record() {
    let garbled = Listed { garbled: true, ..writer_slot() };
    let foreign = Listed { named_kem: STRANGER, ..writer_slot() };
    let broken = [garbled, foreign];
    assert_eq!(broken.len(), 2);
    for slot in broken {
        let record = child_of_genesis(vec![owner_slot(), slot]).record();
        assert_eq!(offered(OWNER, &record).unwrap(), Acceptance::Advanced);
        assert_eq!(reason(offered(WRITER, &record)), RelaySpaceError::SlotRefused);
    }
}

#[test]
fn unknown_roles_and_suites_are_reported_as_newer() {
    let forged = child_of_genesis(vec![owner_slot(), listed(WRITER, 9, WRITER_NONCE)]);
    assert_eq!(refusal(&forged), RelaySpaceError::UnsupportedVersion);
    let mut record = faithful().record();
    record[SUITE_AT] = 2;
    let record = resign(&record, OWNER);
    assert_eq!(reason(offered(OWNER, &record)), RelaySpaceError::UnsupportedVersion);
}

#[test]
fn a_record_may_not_repeat_an_admission_within_itself() {
    let first = listed(STRANGER, 0, [7; 16]);
    let second = listed(NEWCOMER, 0, [7; 16]);
    let forged = child_of_genesis(vec![owner_slot(), writer_slot(), first, second]);
    assert_eq!(refusal(&forged), RelaySpaceError::AdmissionSpent);
}

#[test]
fn a_record_may_not_bring_back_a_spent_admission() {
    let removal = child_of_genesis(vec![owner_slot()]);
    let removed = removal.record();
    let again = |writer: Listed| {
        Forged {
            epoch: 2,
            link: *RecordId::of(&removed).as_bytes(),
            author: OWNER,
            key: [0x55; 32],
            previous: Some(removal.key),
            slots: vec![owner_slot(), writer],
        }
        .record()
    };
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    keys.accept(&owner, &removed).unwrap();
    let returned = again(writer_slot());
    assert_eq!(reason(keys.accept(&owner, &returned)), RelaySpaceError::AdmissionSpent);
    let genesis = genesis();
    let joined = pinned(&[&genesis, &removed, &returned], &returned);
    assert_eq!(reason(joined), RelaySpaceError::AdmissionSpent);
    let renewed = again(listed(WRITER, 0, [0xee; 16]));
    assert_eq!(keys.accept(&owner, &renewed).unwrap(), Acceptance::Advanced);
}
