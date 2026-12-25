use std::cell::RefCell;

use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::KeyVault;
use workspace_runtime::code_notes::{CodeNoteDraft, CodeNotes};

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

#[test]
fn a_code_note_is_added_listed_edited_and_removed() -> Result<()> {
    let scratch = tempfile::tempdir().expect("scratch");
    let checkout = scratch.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let tree = repository
        .find_tree(repository.index().expect("index").write_tree().expect("tree"))
        .expect("find tree");
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").expect("signature");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    let path = checkout.to_str().expect("path");
    let data = tempfile::tempdir().expect("data");
    let store = store::open_peer_sql_store(data.path())?;
    let vault = MemoryVault::default();
    let notes = CodeNotes::new(&store, path);
    let draft = CodeNoteDraft {
        path: "src/a.rs".to_owned(),
        lines: Some((2, 4)),
        text: "first".to_owned(),
        agent: None,
    };
    let added = notes.add(&vault, draft)?;
    assert_eq!(notes.list(Some("src"))?.notes, vec![added.clone()]);
    assert!(notes.list(Some("sr"))?.notes.is_empty());
    let edited = notes.edit(&vault, &added.note.id, "second".to_owned())?;
    assert_eq!(notes.list(None)?.notes, vec![edited]);
    notes.remove(&vault, &added.note.id)?;
    assert!(notes.list(None)?.notes.is_empty());
    assert!(matches!(
        notes.remove(&vault, &added.note.id),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::UnknownNote })
    ));
    Ok(())
}
