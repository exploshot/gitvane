use crate::support::*;
use crate::vectors;
use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::X25519HkdfSha256;
use hpke::{Deserializable, Kem, OpModeR};
use shared_errors::RelaySpaceError;
use shared_types::SpaceRole;
use team_docs::{
    Acceptance, AdmissionCode, DeviceCode, RecordId, RecoveryKey, Seat, SpaceChange, SpaceEntry,
    SpaceIdentity, SpaceKeys, UpdateForm,
};

fn seal_as(keys: &SpaceKeys, author: u8) -> Vec<u8> {
    SpaceEntry::seal(keys, &identity(author), &document(), UpdateForm::Difference, &updates())
        .unwrap()
}

#[test]
fn the_rfc_9180_a2_vector_opens() {
    let secret = <X25519HkdfSha256 as Kem>::PrivateKey::from_bytes(&hex(
        "8057991eef8f1f1af18f4a9491d16a1ce333f695d4db8e38da75975c4478e0fb",
    ))
    .unwrap();
    let encapped = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(&hex(
        "1afa08d3dec047a643885163f1180476fa7ddb54c6a8029ea33f95796bf2ac4a",
    ))
    .unwrap();
    let ciphertext = hex(concat!(
        "1c5250d8034ec2b784ba2cfd69dbdb8af406cfe3ff938e131f0def8c8b60b4db",
        "21993c62ce81883d2dd1b51a28",
    ));
    let opened = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
        &OpModeR::Base,
        &secret,
        &encapped,
        &hex("4f6465206f6e2061204772656369616e2055726e"),
        &ciphertext,
        &hex("436f756e742d30"),
    )
    .unwrap();
    assert_eq!(opened, b"Beauty is truth, truth beauty");
}

#[test]
fn the_key_agreement_key_is_derived_from_the_seed_under_its_own_label() {
    assert_eq!(identity(OWNER).kem_public().as_slice(), hex(vectors::OWNER_KEM_PUBLIC));
    assert_eq!(identity(WRITER).kem_public().as_slice(), hex(vectors::WRITER_KEM_PUBLIC));
}

#[test]
fn the_fixed_epoch_record_is_opened_by_both_devices() {
    for seed in [OWNER, WRITER] {
        let devices = keys_of(seed).status().devices;
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].role, SpaceRole::Admin);
        assert_eq!(devices[1].role, SpaceRole::Writer);
        assert_eq!(devices[1].label, "writer desk");
    }
}

#[test]
fn a_recovery_code_has_a_version_a_checksum_and_its_own_keys() {
    let checksum = vectors::RECOVERY_CHECKSUM;
    let genesis = "99".repeat(32);
    let code = format!("gvr-01{}{genesis}{checksum}", "88".repeat(32));
    let key = RecoveryKey::from_code(&code).unwrap();
    assert_eq!(key.to_code().as_str(), code);
    assert_eq!(key.genesis(), RecordId::from_bytes([0x99; 32]));
    let identity = SpaceIdentity::of_recovery(&key).unwrap();
    assert_eq!(identity.device_id().as_bytes().as_slice(), hex(vectors::RECOVERY_DEVICE));
    assert_eq!(identity.kem_public().as_slice(), hex(vectors::RECOVERY_KEM_PUBLIC));
    let mistyped = format!("gvr-01{}{genesis}{checksum}", "89".repeat(32));
    assert_eq!(reason(RecoveryKey::from_code(&mistyped)), RelaySpaceError::Malformed);
    let newer = format!("gvr-02{}{genesis}{checksum}", "88".repeat(32));
    assert_eq!(reason(RecoveryKey::from_code(&newer)), RelaySpaceError::UnsupportedVersion);
}

#[test]
fn a_removed_device_cannot_follow_and_its_late_entry_is_refused() {
    let mut owner = keys_of(OWNER);
    let mut writer = keys_of(WRITER);
    let record = remove_writer(&owner);
    owner.accept(&identity(OWNER), &record).unwrap();
    let refused = writer.accept(&identity(WRITER), &record);
    assert_eq!(reason(refused), RelaySpaceError::DeviceRemoved);
    let after = seal_as(&owner, OWNER);
    assert_eq!(reason(SpaceEntry::open(&after, &writer)), RelaySpaceError::UnknownEpoch);
    let late = seal_as(&writer, WRITER);
    assert_eq!(reason(SpaceEntry::open(&late, &owner)), RelaySpaceError::UnknownAuthor);
    assert_eq!(owner.status().devices.len(), 1);
    assert!(!record.windows(32).any(|part| part == identity(WRITER).kem_public()));
}

#[test]
fn a_new_device_reads_old_entries_through_the_chain() {
    let mut owner = keys_of(OWNER);
    let old = seal_as(&owner, WRITER);
    let first = admit(&owner, STRANGER, Seat::NewMember);
    owner.accept(&identity(OWNER), &first).unwrap();
    let second = admit(&owner, NEWCOMER, Seat::Owner);
    owner.accept(&identity(OWNER), &second).unwrap();
    let admission =
        AdmissionCode::new("https://relay.example", space(), owner.head(), Some("token")).unwrap();
    let admission = AdmissionCode::decode(&admission.encode().unwrap()).unwrap();
    assert_eq!(admission.invite(), Some("token"));
    let genesis = genesis();
    let log = [genesis.as_slice(), first.as_slice(), second.as_slice()];
    let join = |seed, log: &[&[u8]]| {
        let records = log.iter().copied();
        SpaceKeys::pinned(admission.space(), admission.record(), &identity(seed), records)
    };
    let joined = join(NEWCOMER, &log).unwrap();
    assert_eq!(joined.genesis(), RecordId::of(&genesis));
    assert_eq!(joined.epoch_number(), 2);
    assert!(SpaceEntry::open(&old, &joined).is_ok());
    let gap = [genesis.as_slice(), second.as_slice()];
    assert_eq!(reason(join(NEWCOMER, &gap)), RelaySpaceError::BrokenChain);
    assert_eq!(reason(join(0x44, &log)), RelaySpaceError::NotAdmitted);
}

#[test]
fn an_altered_chain_is_refused() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let record = admit(&keys, NEWCOMER, Seat::NewMember);
    let mut flipped = record.clone();
    flipped[COMMITMENT_AT] ^= 1;
    assert_eq!(reason(keys.accept(&owner, &flipped)), RelaySpaceError::Unauthentic);
    let wrong_commitment = resign(&flipped, OWNER);
    assert_eq!(reason(keys.accept(&owner, &wrong_commitment)), RelaySpaceError::SlotRefused);
    let mut unlinked = record.clone();
    unlinked[LINK_AT].fill(9);
    let unlinked = resign(&unlinked, OWNER);
    assert_eq!(reason(keys.accept(&owner, &unlinked)), RelaySpaceError::BrokenChain);
    let mut by_writer = record.clone();
    by_writer[AUTHOR_AT].copy_from_slice(device(WRITER).device_id().as_bytes());
    let by_writer = resign(&by_writer, WRITER);
    assert_eq!(reason(keys.accept(&owner, &by_writer)), RelaySpaceError::NotAdmin);
    let code = code_of(NEWCOMER);
    let change = SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at: keys.head() };
    let refused = keys.propose(&identity(WRITER), &[change]);
    assert_eq!(reason(refused), RelaySpaceError::NotAdmin);
    assert_eq!(keys.epoch_number(), 0);
}

#[test]
fn the_same_record_twice_is_one_and_a_second_child_is_a_fork() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let record = admit(&keys, NEWCOMER, Seat::NewMember);
    let rival = remove_writer(&keys);
    assert_eq!(keys.accept(&owner, &record).unwrap(), Acceptance::Advanced);
    assert_eq!(keys.accept(&owner, &record).unwrap(), Acceptance::Unchanged);
    assert_eq!(reason(keys.accept(&owner, &rival)), RelaySpaceError::ForeignBranch);
    assert_eq!(keys.head(), RecordId::of(&record));
}

#[test]
fn a_change_that_lost_a_race_is_applied_to_the_winners_list() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let code = code_of(NEWCOMER);
    let change = SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at: keys.head() };
    let winner = remove_writer(&keys);
    let loser = keys.propose(&owner, &[change]).unwrap();
    keys.accept(&owner, &winner).unwrap();
    assert_eq!(reason(keys.accept(&owner, &loser)), RelaySpaceError::ForeignBranch);
    let repeated = keys.propose(&owner, &[change]).unwrap();
    keys.accept(&owner, &repeated).unwrap();
    let devices: Vec<String> =
        keys.status().devices.into_iter().map(|listed| listed.device_id).collect();
    assert_eq!(devices.len(), 2);
    assert!(devices.contains(&device(NEWCOMER).device_id().to_hex()));
    assert!(!devices.contains(&device(WRITER).device_id().to_hex()));
}

#[test]
fn a_recovery_device_can_admit_a_replacement_and_rotate_itself() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let first = RecoveryKey::generate(keys.genesis()).unwrap();
    let recovery = SpaceIdentity::of_recovery(&first).unwrap();
    let code = DeviceCode::new(&recovery, "recovery").unwrap();
    let record =
        keys.propose(&owner, &[SpaceChange::Recovery(Some((&code, keys.head())))]).unwrap();
    keys.accept(&owner, &record).unwrap();
    let genesis = genesis();
    let log = [genesis.as_slice(), record.as_slice()];
    let unlocked = SpaceKeys::pinned(space(), keys.head(), &recovery, log).unwrap();
    let replacement = code_of(NEWCOMER);
    let next = SpaceIdentity::of_recovery(&RecoveryKey::generate(keys.genesis()).unwrap()).unwrap();
    let next = DeviceCode::new(&next, "recovery").unwrap();
    let rotated = unlocked
        .propose(
            &recovery,
            &[
                SpaceChange::Admit {
                    code: &replacement,
                    seat: Seat::Owner,
                    pasted_at: unlocked.head(),
                },
                SpaceChange::Recovery(Some((&next, unlocked.head()))),
            ],
        )
        .unwrap();
    keys.accept(&owner, &rotated).unwrap();
    let devices = keys.status().devices;
    assert_eq!(devices.len(), 4);
    let recoveries: Vec<_> =
        devices.iter().filter(|listed| listed.role == SpaceRole::Recovery).collect();
    assert_eq!(recoveries.len(), 1);
    assert_eq!(recoveries[0].device_id, next.device().to_hex());
}

#[test]
fn a_change_may_not_remove_the_last_admin_or_add_a_device_twice() {
    let owner = identity(OWNER);
    let keys = keys_of(OWNER);
    let last = SpaceChange::RemoveDevice(device(OWNER).device_id());
    assert_eq!(reason(keys.propose(&owner, &[last])), RelaySpaceError::NoAdminLeft);
    let code = code_of(WRITER);
    let again = SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at: keys.head() };
    assert_eq!(reason(keys.propose(&owner, &[again])), RelaySpaceError::DuplicateDevice);
}

#[test]
fn an_altered_or_oversized_code_is_refused() {
    let encoded = code_of(NEWCOMER).encode().unwrap();
    assert_eq!(DeviceCode::decode(&encoded).unwrap().label(), "newcomer");
    let shouted = format!("gvd-{}", encoded[4..].to_ascii_uppercase());
    assert_eq!(reason(DeviceCode::decode(&shouted)), RelaySpaceError::Malformed);
    let mut altered = encoded.into_bytes();
    let last = altered.len() - 1;
    altered[last] = if altered[last] == b'0' { b'1' } else { b'0' };
    let altered = String::from_utf8(altered).unwrap();
    assert_eq!(reason(DeviceCode::decode(&altered)), RelaySpaceError::Unauthentic);
    let oversized = format!("gvd-{}", "0".repeat(4096));
    assert_eq!(reason(DeviceCode::decode(&oversized)), RelaySpaceError::TooLarge);
    let label = "x".repeat(65);
    let refused = DeviceCode::new(&identity(NEWCOMER), &label);
    assert_eq!(reason(refused), RelaySpaceError::TooLarge);
}

#[test]
fn an_admission_code_names_only_a_bare_secure_or_loopback_origin() {
    let admitted = |origin: &str, invite: Option<&str>| {
        AdmissionCode::new(origin, space(), RecordId::of(b"record"), invite)
    };
    let accepted = [
        "https://relay.example",
        "https://relay.example:8443/",
        "http://localhost:8080",
        "http://127.0.0.1:8080",
        "http://[::1]:8080",
    ];
    let refused = [
        "http://relay.example",
        "ftp://relay.example",
        "https://relay@evil.example",
        "https://relay.example/x",
        "https://relay.example?x=1",
        "https://relay.example#x",
        "https://",
    ];
    assert_eq!((accepted.len(), refused.len()), (5, 7));
    for origin in accepted {
        assert!(admitted(origin, None).is_ok(), "{origin}");
    }
    for origin in refused {
        assert_eq!(reason(admitted(origin, None)), RelaySpaceError::Malformed, "{origin}");
    }
    let spaced = admitted("https://relay.example", Some("two words"));
    assert_eq!(reason(spaced), RelaySpaceError::Malformed);
}

#[test]
fn a_used_admission_never_works_again_but_a_new_code_does() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let code = code_of(NEWCOMER);
    let pasted = SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at: keys.head() };
    let record = keys.propose(&owner, &[pasted]).unwrap();
    keys.accept(&owner, &record).unwrap();
    let again = keys.propose(&owner, &[pasted]).unwrap();
    keys.accept(&owner, &again).unwrap();
    assert_eq!(keys.status().devices.len(), 3);
    let gone = SpaceChange::RemoveDevice(device(NEWCOMER).device_id());
    let record = keys.propose(&owner, &[gone]).unwrap();
    keys.accept(&owner, &record).unwrap();
    let repasted =
        SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at: keys.head() };
    assert_eq!(reason(keys.propose(&owner, &[repasted])), RelaySpaceError::AdmissionSpent);
    let renewed = code_of(NEWCOMER);
    let readmit =
        SpaceChange::Admit { code: &renewed, seat: Seat::NewMember, pasted_at: keys.head() };
    let record = keys.propose(&owner, &[readmit]).unwrap();
    keys.accept(&owner, &record).unwrap();
    assert_eq!(keys.status().devices.len(), 3);
}

#[test]
fn a_second_unused_code_pasted_before_a_removal_does_not_bring_the_device_back() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let spare = code_of(NEWCOMER);
    let stored = SpaceChange::Admit { code: &spare, seat: Seat::NewMember, pasted_at: keys.head() };
    let record = admit(&keys, NEWCOMER, Seat::NewMember);
    keys.accept(&owner, &record).unwrap();
    let gone = SpaceChange::RemoveDevice(device(NEWCOMER).device_id());
    let record = keys.propose(&owner, &[gone]).unwrap();
    keys.accept(&owner, &record).unwrap();
    assert_eq!(reason(keys.propose(&owner, &[stored])), RelaySpaceError::AdmissionSpent);
}

#[test]
fn a_listed_device_asked_for_another_role_is_an_error() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let code = code_of(NEWCOMER);
    let writer = SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at: keys.head() };
    let record = keys.propose(&owner, &[writer]).unwrap();
    keys.accept(&owner, &record).unwrap();
    let own = SpaceChange::Admit { code: &code, seat: Seat::Owner, pasted_at: keys.head() };
    assert_eq!(reason(keys.propose(&owner, &[own])), RelaySpaceError::DuplicateDevice);
}

#[test]
fn a_stored_seat_under_another_member_is_refused() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let record = admit(&keys, NEWCOMER, Seat::NewMember);
    keys.accept(&owner, &record).unwrap();
    let code = code_of(STRANGER);
    let listed = SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at: keys.head() };
    let record = keys.propose(&owner, &[listed]).unwrap();
    keys.accept(&owner, &record).unwrap();
    let alice = device(NEWCOMER).device_id();
    let devices = keys.status().devices;
    let member = &devices.iter().find(|one| one.device_id == alice.to_hex()).unwrap().member_id;
    let member: [u8; 16] = hex(member).try_into().unwrap();
    let seat = Seat::SameMemberAs(alice);
    let stored = SpaceChange::Admit { code: &code, seat, pasted_at: keys.head() };
    assert_eq!(reason(keys.propose(&owner, &[stored])), RelaySpaceError::DuplicateDevice);
    let both = [stored, SpaceChange::RemoveMember(member)];
    assert_eq!(reason(keys.propose(&owner, &both)), RelaySpaceError::DuplicateDevice);
}

#[test]
fn a_recovery_code_pasted_before_a_removal_does_not_bring_it_back() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let recovery =
        SpaceIdentity::of_recovery(&RecoveryKey::generate(keys.genesis()).unwrap()).unwrap();
    let used = DeviceCode::new(&recovery, "recovery").unwrap();
    let spare = DeviceCode::new(&recovery, "recovery").unwrap();
    let stored = SpaceChange::Recovery(Some((&spare, keys.head())));
    let set = SpaceChange::Recovery(Some((&used, keys.head())));
    for change in [set, SpaceChange::Recovery(None)] {
        let record = keys.propose(&owner, &[change]).unwrap();
        keys.accept(&owner, &record).unwrap();
    }
    assert_eq!(reason(keys.propose(&owner, &[stored])), RelaySpaceError::AdmissionSpent);
}

#[test]
fn a_paste_on_an_unknown_or_losing_record_asks_for_a_new_one() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let winner = remove_writer(&keys);
    let loser = admit(&keys, STRANGER, Seat::NewMember);
    keys.accept(&owner, &winner).unwrap();
    let code = code_of(NEWCOMER);
    let strangers = [RecordId::of(b"record"), RecordId::of(&loser)];
    assert_eq!(strangers.len(), 2);
    for pasted_at in strangers {
        let change = SpaceChange::Admit { code: &code, seat: Seat::NewMember, pasted_at };
        assert_eq!(reason(keys.propose(&owner, &[change])), RelaySpaceError::UnknownEpoch);
    }
}

#[test]
fn a_removal_already_done_does_not_drop_the_rest_of_the_change() {
    let owner = identity(OWNER);
    let mut keys = keys_of(OWNER);
    let record = admit(&keys, NEWCOMER, Seat::NewMember);
    keys.accept(&owner, &record).unwrap();
    let winner = remove_writer(&keys);
    keys.accept(&owner, &winner).unwrap();
    let both = [
        SpaceChange::RemoveDevice(device(WRITER).device_id()),
        SpaceChange::RemoveDevice(device(NEWCOMER).device_id()),
    ];
    let record = keys.propose(&owner, &both).unwrap();
    keys.accept(&owner, &record).unwrap();
    assert_eq!(keys.status().devices.len(), 1);
}
