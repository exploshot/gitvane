use std::collections::BTreeSet;

use crate::support::*;
use crate::vectors;
use loro::{ExportMode, LoroDoc};
use shared_errors::{Error, RelaySpaceError, Result, TeamDocumentRejection};
use team_docs::{
    Acceptance, DocumentIdentity, MAX_ENTRY_BYTES, MAX_PAYLOAD_BYTES, MultiplanDocument,
    ProgrammeOutline, ProgrammeStatement, RecordId, Seat, SpaceEntry, SpaceId, SpaceKeys,
    StateOutcome, TeamDocument, TeamDocumentKind, Threads, UpdateForm, UpdateOrigin, open_document,
};

fn sealed(keys: &SpaceKeys, author: u8) -> Vec<u8> {
    SpaceEntry::seal(keys, &identity(author), &document(), UpdateForm::Difference, &updates())
        .unwrap()
}

#[test]
fn an_entry_round_trips_with_its_document_signer_and_origin() {
    let entry = sealed(&keys_of(WRITER), WRITER);
    let opened = SpaceEntry::open(&entry, &keys_of(OWNER)).unwrap();
    let origin = UpdateOrigin::Space { space: space(), identity: document() };
    assert_eq!(opened.origin(), &origin);
    assert_eq!(opened.document(), document().name());
    assert_eq!(opened.signer(), device(WRITER).device_id());
    assert_eq!(opened.form(), UpdateForm::Difference);
    assert_eq!(opened.payload(), updates());
    let replica = open_document(opened.document(), 3).unwrap();
    replica.merge(opened.payload()).unwrap();
    assert_eq!(replica.record_count(), 0);
}

#[test]
fn equal_content_never_gives_equal_entries() {
    let keys = keys_of(OWNER);
    assert_ne!(sealed(&keys, OWNER), sealed(&keys, OWNER));
}

#[test]
fn the_fixed_envelope_vector_passes_every_check_up_to_its_payload() {
    let vector = hex(vectors::ENTRY);
    assert_eq!(forge(OWNER, &hex(vectors::ENTRY_PLAINTEXT)), vector);
    let refused = SpaceEntry::open(&vector, &keys_of(OWNER));
    assert_eq!(reason(refused), RelaySpaceError::Malformed);
}

#[test]
fn changed_truncated_and_extended_entries_are_refused() {
    let keys = keys_of(OWNER);
    let entry = sealed(&keys, OWNER);
    let mut refused = 0;
    for index in 0..entry.len() {
        let mut altered = entry.clone();
        altered[index] ^= 1;
        assert!(SpaceEntry::open(&altered, &keys).is_err(), "byte {index}");
        assert!(SpaceEntry::open(&entry[..index], &keys).is_err(), "length {index}");
        refused += 1;
    }
    assert!(refused > SIGNATURE_BYTES);
    let extended = [entry.as_slice(), &[0]].concat();
    assert_eq!(reason(SpaceEntry::open(&extended, &keys)), RelaySpaceError::Unauthentic);
}

#[test]
fn oversized_input_is_refused() {
    let keys = keys_of(OWNER);
    let oversized = vec![0; MAX_ENTRY_BYTES + 1];
    assert_eq!(reason(SpaceEntry::open(&oversized, &keys)), RelaySpaceError::TooLarge);
    let payload = vec![0; MAX_PAYLOAD_BYTES + 1];
    let refused =
        SpaceEntry::seal(&keys, &identity(OWNER), &document(), UpdateForm::Difference, &payload);
    assert_eq!(reason(refused), RelaySpaceError::TooLarge);
    let forged = forge(OWNER, &plaintext(0, &payload, &[]));
    assert_eq!(reason(SpaceEntry::open(&forged, &keys)), RelaySpaceError::TooLarge);
}

#[test]
fn newer_entries_are_told_apart_from_garbage_only_when_signed() {
    let keys = keys_of(OWNER);
    for (index, value) in [(3, b'2'), (4, 3)] {
        let mut newer = sealed(&keys, OWNER);
        newer[index] = value;
        assert_eq!(reason(SpaceEntry::open(&newer, &keys)), RelaySpaceError::Unauthentic);
        let newer = resign(&newer, OWNER);
        assert_eq!(reason(SpaceEntry::open(&newer, &keys)), RelaySpaceError::UnsupportedVersion);
    }
    let form = forge(OWNER, &plaintext(2, &updates(), &[]));
    assert_eq!(reason(SpaceEntry::open(&form, &keys)), RelaySpaceError::UnsupportedVersion);
    let kind = forge(OWNER, &plaintext_of(9, 0, &updates(), &[]));
    assert_eq!(reason(SpaceEntry::open(&kind, &keys)), RelaySpaceError::UnsupportedVersion);
}

#[test]
fn a_device_admitted_later_may_not_write_under_an_older_record() {
    let mut keys = keys_of(OWNER);
    let next = admit(&keys, NEWCOMER, Seat::NewMember);
    keys.accept(&identity(OWNER), &next).unwrap();
    let backdated = forge(NEWCOMER, &plaintext(0, &updates(), &[]));
    assert_eq!(reason(SpaceEntry::open(&backdated, &keys)), RelaySpaceError::UnknownAuthor);
}

#[test]
fn an_entry_of_another_space_is_refused_even_with_a_rewritten_space_id() {
    let keys = keys_of(OWNER);
    let identity = identity(OWNER);
    let (other, _) = SpaceKeys::create(SpaceId::from_bytes([1; 16]), &identity, "owner").unwrap();
    let entry = sealed(&keys, OWNER);
    assert_eq!(reason(SpaceEntry::open(&entry, &other)), RelaySpaceError::WrongSpace);
    let mut moved = entry;
    moved[SPACE_AT].fill(1);
    let moved = resign(&moved, OWNER);
    assert_eq!(reason(SpaceEntry::open(&moved, &other)), RelaySpaceError::UnknownEpoch);
}

#[test]
fn an_entry_moved_to_another_epoch_is_refused() {
    let mut keys = keys_of(OWNER);
    let entry = sealed(&keys, OWNER);
    let next = admit(&keys, NEWCOMER, Seat::NewMember);
    assert_eq!(keys.accept(&identity(OWNER), &next).unwrap(), Acceptance::Advanced);
    let mut moved = entry.clone();
    moved[LINK_AT].copy_from_slice(RecordId::of(&next).as_bytes());
    let moved = resign(&moved, OWNER);
    assert_eq!(reason(SpaceEntry::open(&moved, &keys)), RelaySpaceError::Unauthentic);
    let mut unknown = entry;
    unknown[LINK_AT].fill(9);
    let unknown = resign(&unknown, OWNER);
    assert_eq!(reason(SpaceEntry::open(&unknown, &keys)), RelaySpaceError::UnknownEpoch);
}

#[test]
fn a_swapped_author_or_signature_is_refused() {
    let keys = keys_of(OWNER);
    let entry = sealed(&keys, OWNER);
    let mut claimed = entry.clone();
    claimed[AUTHOR_AT].copy_from_slice(device(WRITER).device_id().as_bytes());
    assert_eq!(reason(SpaceEntry::open(&claimed, &keys)), RelaySpaceError::Unauthentic);
    let claimed = resign(&claimed, WRITER);
    assert_eq!(reason(SpaceEntry::open(&claimed, &keys)), RelaySpaceError::Unauthentic);
    let mut outsider = entry;
    outsider[AUTHOR_AT].copy_from_slice(device(STRANGER).device_id().as_bytes());
    let outsider = resign(&outsider, STRANGER);
    assert_eq!(reason(SpaceEntry::open(&outsider, &keys)), RelaySpaceError::UnknownAuthor);
}

#[test]
fn the_document_comes_only_from_inside_the_ciphertext() {
    let keys = keys_of(OWNER);
    let opened = SpaceEntry::open(&sealed(&keys, OWNER), &keys).unwrap();
    let other =
        DocumentIdentity::new(&"b".repeat(40), TeamDocumentKind::Threads, "feature/x").unwrap();
    assert_ne!(opened.document(), other.name());
    assert!(opened.document().starts_with("branch-review-threads-"));
    let personal = DocumentIdentity::new(&"a".repeat(40), TeamDocumentKind::ReadMarks, "feature/x");
    assert_eq!(reason(personal), RelaySpaceError::PersonalDocument);
}

#[test]
fn zero_padding_is_accepted_and_other_padding_is_refused() {
    let keys = keys_of(OWNER);
    let padded = forge(OWNER, &plaintext(0, &updates(), &[0, 0]));
    assert!(SpaceEntry::open(&padded, &keys).is_ok());
    let smuggled = forge(OWNER, &plaintext(0, &updates(), &[0, 1]));
    assert_eq!(reason(SpaceEntry::open(&smuggled, &keys)), RelaySpaceError::Malformed);
}

#[test]
fn only_an_admin_may_publish_a_full_export() {
    let keys = keys_of(OWNER);
    let refused =
        SpaceEntry::seal(&keys, &identity(WRITER), &document(), UpdateForm::FullExport, &updates());
    assert_eq!(reason(refused), RelaySpaceError::NotAdmin);
    let forged = forge(WRITER, &plaintext(1, &updates(), &[]));
    assert_eq!(reason(SpaceEntry::open(&forged, &keys)), RelaySpaceError::NotAdmin);
}

#[test]
fn a_snapshot_payload_is_refused_on_both_sides() {
    let keys = keys_of(OWNER);
    let snapshot = TeamDocument::<Threads>::new(7).unwrap().snapshot().unwrap();
    let refused =
        SpaceEntry::seal(&keys, &identity(OWNER), &document(), UpdateForm::Difference, &snapshot);
    assert_eq!(reason(refused), RelaySpaceError::SnapshotRefused);
    let forged = forge(OWNER, &plaintext(0, &snapshot, &[]));
    assert_eq!(reason(SpaceEntry::open(&forged, &keys)), RelaySpaceError::SnapshotRefused);
}

#[test]
fn a_reused_operation_id_names_the_author() {
    let alice = updates();
    let bob = TeamDocument::<Threads>::new(9).unwrap().all_updates().unwrap();
    let forger = LoroDoc::new();
    forger.import(&bob).unwrap();
    forger.set_peer_id(7).unwrap();
    forger.get_map("meta").insert("forged-a", true).unwrap();
    forger.get_map("meta").insert("forged-b", true).unwrap();
    forger.commit();
    let forged = forger.export(ExportMode::all_updates()).unwrap();
    let keys = keys_of(OWNER);
    let entry = forge(WRITER, &plaintext(0, &forged, &[]));
    let opened = SpaceEntry::open(&entry, &keys).unwrap();
    let replica = open_document(opened.document(), 3).unwrap();
    replica.merge_stored(&alice).unwrap();
    replica.merge_stored(&bob).unwrap();
    let refused = replica.merge(opened.payload()).map_err(|error| opened.attribute(error));
    let author = *device(WRITER).device_id().as_bytes();
    assert_eq!(reason(refused), RelaySpaceError::ReusedOperation { author });
}

fn programme_of(space: SpaceId, id: &str) -> DocumentIdentity {
    DocumentIdentity::programme(space, &"a".repeat(40), id).unwrap()
}

fn outline_only() -> ProgrammeStatement {
    ProgrammeStatement {
        outline: ProgrammeOutline { title: "Rollout".to_owned(), goal: None },
        groups: Vec::new(),
        plans: Vec::new(),
        dependencies: Vec::new(),
        facts: Vec::new(),
    }
}

#[test]
fn a_programme_shows_only_members_and_stays_in_its_space() {
    let programme = programme_of(space(), "programme");
    let document = MultiplanDocument::named(&programme.name(), 1).unwrap();
    for author in [OWNER, WRITER] {
        document.state(&device(author), Some(&outline_only())).unwrap();
    }
    let hex_of = |seed: u8| device(seed).device_id().to_hex();
    let authors = |members: &[u8]| {
        let members = members.iter().copied().map(hex_of).collect();
        document.programme(&members).unwrap().map(|programme| programme.authors)
    };
    assert_eq!(authors(&[OWNER, WRITER]).map(|authors| authors.len()), Some(2));
    assert_eq!(authors(&[OWNER]), Some(vec![hex_of(OWNER)]));
    assert_eq!(authors(&[]), None);

    let elsewhere = programme_of(SpaceId::from_bytes([9; 16]), "programme");
    assert_ne!(elsewhere.name(), programme.name());
    let updates = document.all_updates().unwrap();
    let keys = keys_of(OWNER);
    let form = UpdateForm::Difference;
    let entry = SpaceEntry::seal(&keys, &identity(OWNER), &elsewhere, form, &updates).unwrap();
    assert_eq!(reason(SpaceEntry::open(&entry, &keys)), RelaySpaceError::WrongSpace);
}

#[test]
fn a_programme_record_forged_for_another_member_is_refused_also_in_a_full_export() {
    let programme = programme_of(space(), "programme");
    let statement = outline_only();
    let members = [OWNER, WRITER].map(|seed| device(seed).device_id().to_hex());
    let members = BTreeSet::from(members);
    let stated = |author: u8, name: &str| {
        let document = MultiplanDocument::named(name, u64::from(author)).unwrap();
        let stated = document.state(&device(author), Some(&statement)).unwrap();
        assert_eq!(stated, StateOutcome::Stated);
        document.all_updates().unwrap()
    };
    let merged = |signer: u8, form: UpdateForm, payload: &[u8]| -> Result<Vec<String>> {
        let entry =
            SpaceEntry::seal(&keys_of(signer), &identity(signer), &programme, form, payload);
        let opened = SpaceEntry::open(&entry.unwrap(), &keys_of(OWNER)).unwrap();
        let document = MultiplanDocument::named(opened.document(), 3).unwrap();
        document.merge(opened.payload())?;
        Ok(document.programme(&members)?.unwrap().authors)
    };
    let refused = |merged: Result<Vec<String>>| {
        let invalid = TeamDocumentRejection::SignatureInvalid;
        assert!(matches!(merged, Err(Error::TeamDocument { reason }) if reason == invalid));
    };
    let honest = stated(WRITER, &programme.name());
    let kept = merged(OWNER, UpdateForm::FullExport, &honest).unwrap();
    assert_eq!(kept, [device(WRITER).device_id().to_hex()]);
    for (signer, form, victim) in
        [(WRITER, UpdateForm::Difference, OWNER), (OWNER, UpdateForm::FullExport, WRITER)]
    {
        let forger = LoroDoc::new();
        forger.import(&stated(signer, &programme.name())).unwrap();
        let outlines = forger.get_map("outlines");
        let mut own = Vec::new();
        outlines.for_each(|key, _| own.push(key.to_owned()));
        assert_eq!(own.len(), 1);
        let hex_of = |seed: u8| device(seed).device_id().to_hex();
        outlines.insert(&own[0].replace(&hex_of(signer), &hex_of(victim)), true).unwrap();
        forger.commit();
        refused(merged(signer, form, &forger.export(ExportMode::all_updates()).unwrap()));
        refused(merged(signer, form, &stated(victim, &programme_of(space(), "other").name())));
    }
}
