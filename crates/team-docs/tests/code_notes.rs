use std::cell::RefCell;

use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{DiffSide, MAX_TEAM_DOCUMENT_BYTES, ReviewAnchor};
use team_docs::{CodeNote, CodeNotesDocument, DeviceKey, KeyVault, ThreadAnchor};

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
        document.state_note(key, &note((random >> 20) % NOTE_IDS, text))?;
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
