use std::cell::RefCell;
use std::path::Path;

use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::KeyVault;
use workspace_runtime::code_notes::{CodeNoteDraft, CodeNoteEntry, CodeNotes, line_range};

const FILE: &str = "src/a.rs";
const CONTENT: &str = "one\ntwo\nthree\n";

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

fn committed(checkout: &Path) {
    let repository = git2::Repository::init(checkout).expect("repository");
    std::fs::create_dir(checkout.join("src")).expect("directory");
    std::fs::write(checkout.join(FILE), CONTENT).expect("file");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(FILE)).expect("staged");
    let tree = repository.find_tree(index.write_tree().expect("tree")).expect("find tree");
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").expect("signature");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
}

fn draft() -> CodeNoteDraft {
    CodeNoteDraft {
        path: FILE.to_owned(),
        lines: line_range(Some(2), Some(3)),
        text: "first".to_owned(),
        agent: None,
        checked: None,
    }
}

fn elsewhere<T: std::fmt::Debug>(outcome: Result<T>) {
    assert!(matches!(
        outcome,
        Err(Error::TeamDocument { reason: TeamDocumentRejection::OwnedElsewhere })
    ));
}

#[test]
fn a_code_note_is_added_listed_edited_and_removed() -> Result<()> {
    let scratch = tempfile::tempdir().expect("scratch");
    let checkout = scratch.path().join("checkout");
    committed(&checkout);
    let path = checkout.to_str().expect("path");
    let data = tempfile::tempdir().expect("data");
    let store = store::open_peer_sql_store(data.path())?;
    let vault = MemoryVault::default();
    let notes = CodeNotes::new(&store, path);
    let added = notes.add(&vault, draft())?;
    let current =
        CodeNoteEntry { held: added.clone(), older_version: false, unknown_device: false };
    assert_eq!(notes.list(&vault, Some("src"))?.notes, vec![current]);
    assert!(notes.list(&vault, Some("sr"))?.notes.is_empty());
    let edited = notes.edit(&vault, &added.note.id, "second".to_owned())?;
    std::fs::write(checkout.join(FILE), "changed\n").expect("changed");
    let older = notes.list(&vault, None)?.notes;
    assert_eq!(older.len(), 1);
    assert!(older[0].older_version);
    assert_eq!(older[0].held.note.text, edited.note.text);
    assert_eq!(older[0].held.note.anchor.anchor.line_start, 0);
    notes.remove(&vault, &added.note.id)?;
    assert!(notes.list(&vault, None)?.notes.is_empty());
    assert!(matches!(
        notes.remove(&vault, &added.note.id),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::UnknownNote })
    ));
    Ok(())
}

#[test]
fn a_second_checkout_neither_writes_nor_reads_the_notes_of_the_first() -> Result<()> {
    let scratch = tempfile::tempdir().expect("scratch");
    let checkout = scratch.path().join("checkout");
    committed(&checkout);
    let path = checkout.to_str().expect("path");
    let clone = scratch.path().join("clone");
    git2::Repository::clone(path, &clone).expect("clone");
    let data = tempfile::tempdir().expect("data");
    let store = store::open_peer_sql_store(data.path())?;
    let vault = MemoryVault::default();
    let notes = CodeNotes::new(&store, path);
    notes.add(&vault, draft())?;
    let document = notes.list(&vault, None)?.document;
    let changes = store::list_team_changes(&store, &document)?;
    let other = CodeNotes::new(&store, clone.to_str().expect("path"));
    elsewhere(other.add(&vault, draft()));
    elsewhere(other.list(&vault, None));
    assert_eq!(store::list_team_changes(&store, &document)?, changes);
    Ok(())
}

#[test]
fn a_note_checked_against_another_version_of_the_file_is_refused() -> Result<()> {
    let scratch = tempfile::tempdir().expect("scratch");
    let checkout = scratch.path().join("checkout");
    committed(&checkout);
    let path = checkout.to_str().expect("path");
    let data = tempfile::tempdir().expect("data");
    let store = store::open_peer_sql_store(data.path())?;
    let vault = MemoryVault::default();
    let notes = CodeNotes::new(&store, path);
    let checked = notes.current_blob(FILE, None)?;
    assert!(checked.is_some());
    std::fs::write(checkout.join(FILE), "inserted\nchanged\n").expect("changed");
    let refused = notes.add(&vault, CodeNoteDraft { checked, ..draft() });
    assert!(matches!(refused, Err(Error::WorkingFileStale { .. })));
    assert!(notes.list(&vault, None)?.notes.is_empty());
    Ok(())
}

#[test]
fn a_single_line_is_a_range_of_one() {
    assert_eq!(line_range(Some(3), None), Some((3, 3)));
    assert_eq!(line_range(None, None), None);
}
