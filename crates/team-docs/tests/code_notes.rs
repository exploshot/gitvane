use std::cell::RefCell;

use loro::{ExportMode, LoroDoc};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{DiffSide, MAX_TEAM_DOCUMENT_BYTES, ReviewAnchor};
use team_docs::{
    CodeNote, CodeNotesDocument, DeviceKey, KeyVault, MAX_CODE_NOTE_TEXT_BYTES, MAX_CODE_NOTES,
    ThreadAnchor,
};

const DOCUMENT: &str = "code-notes-fixture";
const SEED: u64 = 4211;
const MULTIPLIER: u64 = 6_364_136_223_846_793_005;
const OPERATIONS: usize = 48;
const NOTE_IDS: u64 = 6;
const VECTOR_BYTES: usize = 1536 * 8;

#[derive(Default)]
struct MemoryVault(RefCell<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.borrow_mut() = Some(secret.to_vec());
        Ok(())
    }
}

fn device() -> Result<DeviceKey> {
    Ok(DeviceKey::load_or_create_marked(&MemoryVault::default())?.0)
}

fn note(id: u64, text: String) -> CodeNote {
    CodeNote {
        id: format!("note-{id}"),
        anchor: ThreadAnchor::kept(ReviewAnchor {
            file_path: "src/a.rs".to_owned(),
            side: DiffSide::New,
            line_start: 1,
            line_end: 2,
            base_oid: String::new(),
            head_oid: String::new(),
            context_hash: String::new(),
            target_hash: String::new(),
        }),
        removed: text.is_empty(),
        text,
        agent: None,
        created_at: 1,
        edited_at: 1,
    }
}

#[test]
fn code_notes_merge_commutes_and_repeats() -> Result<()> {
    let replicas = [
        (CodeNotesDocument::named(DOCUMENT, 1)?, device()?),
        (CodeNotesDocument::named(DOCUMENT, 2)?, device()?),
    ];
    let mut random = SEED;
    let mut applied = 0;
    for step in 0..OPERATIONS {
        random = random.wrapping_mul(MULTIPLIER).wrapping_add(1);
        let (document, key) = &replicas[usize::from((random >> 63) == 1)];
        let text = match (random >> 40) % 4 {
            0 => String::new(),
            _ => format!("text {step}"),
        };
        match document.state_note(key, &note((random >> 20) % NOTE_IDS, text)) {
            Ok(()) | Err(Error::TeamDocument { reason: TeamDocumentRejection::UnknownNote }) => {}
            Err(error) => return Err(error),
        }
        applied += 1;
    }
    assert_eq!(applied, OPERATIONS);
    let first = replicas[0].0.all_updates()?;
    let second = replicas[1].0.all_updates()?;
    let forward = CodeNotesDocument::named(DOCUMENT, 3)?;
    forward.merge(&first)?;
    forward.merge(&second)?;
    let backward = CodeNotesDocument::named(DOCUMENT, 4)?;
    backward.merge(&second)?;
    backward.merge(&first)?;
    backward.merge(&second)?;
    backward.merge(&first)?;
    assert!(!forward.notes()?.is_empty());
    assert_eq!(forward.notes()?, backward.notes()?);
    Ok(())
}

#[test]
fn an_oversize_import_is_rejected() -> Result<()> {
    let document = CodeNotesDocument::named(DOCUMENT, 1)?;
    let refused = document.merge(&vec![0; MAX_TEAM_DOCUMENT_BYTES + 1]);
    assert!(matches!(
        refused,
        Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge })
    ));
    Ok(())
}

#[test]
fn a_vector_sized_payload_is_refused_and_not_stored() -> Result<()> {
    let document = CodeNotesDocument::named(DOCUMENT, 1)?;
    let refused = document.state_note(&device()?, &note(1, "7".repeat(VECTOR_BYTES)));
    assert!(matches!(
        refused,
        Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge })
    ));
    assert!(document.notes()?.is_empty());
    Ok(())
}

fn filled(peer: u64, first: u64) -> Result<(CodeNotesDocument, usize)> {
    let document = CodeNotesDocument::named(DOCUMENT, peer)?;
    let key = device()?;
    let text = "n".repeat(MAX_CODE_NOTE_TEXT_BYTES);
    for added in 0..MAX_CODE_NOTES {
        let id = first + u64::try_from(added).expect("count");
        match document.state_note(&key, &note(id, text.clone())) {
            Ok(()) => {}
            Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge }) => {
                return Ok((document, added));
            }
            Err(error) => return Err(error),
        }
    }
    panic!("no local cap");
}

#[test]
fn two_documents_filled_to_the_local_cap_still_merge() -> Result<()> {
    let (first, first_count) = filled(1, 0)?;
    let (second, second_count) = filled(2, 10_000)?;
    assert!(first_count > 0 && second_count > 0);
    let merged = CodeNotesDocument::named(DOCUMENT, 3)?;
    merged.merge(&first.all_updates()?)?;
    merged.merge(&second.all_updates()?)?;
    assert_eq!(merged.notes()?.len(), first_count + second_count + 2);
    Ok(())
}

#[test]
fn a_note_deleted_by_somebody_else_is_refused() -> Result<()> {
    let document = CodeNotesDocument::named(DOCUMENT, 1)?;
    document.state_note(&device()?, &note(1, "kept".to_owned()))?;
    let other = LoroDoc::new();
    other.import(&document.all_updates()?).expect("import");
    let records = other.get_map("notes");
    let mut keys = Vec::new();
    records.for_each(|key, _| keys.push(key.to_owned()));
    assert_eq!(keys.len(), 1);
    records.delete(&keys[0]).expect("delete");
    other.commit();
    let deleted = other.export(ExportMode::all_updates()).expect("export");
    let fresh = CodeNotesDocument::named(DOCUMENT, 2)?;
    for replica in [&document, &fresh] {
        assert!(matches!(
            replica.merge(&deleted),
            Err(Error::TeamDocument { reason: TeamDocumentRejection::ForeignDeletion })
        ));
    }
    assert_eq!(document.notes()?.len(), 1);
    Ok(())
}

#[test]
fn a_full_document_refuses_a_note_below_the_author_cap() -> Result<()> {
    let merged = CodeNotesDocument::named(DOCUMENT, 9)?;
    let mut alone = 0;
    for peer in 1..=5 {
        let (document, count) = filled(peer, peer * 10_000)?;
        merged.merge(&document.all_updates()?)?;
        alone = count;
    }
    let key = device()?;
    let text = "n".repeat(MAX_CODE_NOTE_TEXT_BYTES);
    let mut added = 0;
    let refused = loop {
        match merged.state_note(&key, &note(90_000 + added, text.clone())) {
            Ok(()) => added += 1,
            Err(error) => break error,
        }
    };
    assert!(matches!(refused, Error::TeamDocument { reason: TeamDocumentRejection::TooLarge }));
    assert!(added < u64::try_from(alone).expect("count"));
    Ok(())
}
