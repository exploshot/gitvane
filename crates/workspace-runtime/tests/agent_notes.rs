use std::cell::RefCell;
use std::path::Path;

use shared_errors::{AgentToolingRejection, Error, Result, TeamDocumentRejection};
use store::SqlStore;
use team_docs::{CodeNotesDocument, KeyVault};
use workspace_runtime::agent_notes::{
    AgentNoteRequest, AgentNoteWriter, MAX_AGENT_RUN_NOTES, set_agent_notes_allowed,
    show_agent_notes_allowed,
};
use workspace_runtime::code_notes::{AuthoredCodeNote, CodeNoteDraft, CodeNotes, line_range};
use workspace_runtime::repository_scope::repository_identity_from_directory;

const FILE: &str = "a.rs";
const CONTENT: &str = "one\ntwo\nthree\n";
const AGENT: &str = "codex, run 01";
const OTHER_AGENT: &str = "codex, run 02";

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
    std::fs::write(checkout.join(FILE), CONTENT).expect("file");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(FILE)).expect("staged");
    let tree = repository.find_tree(index.write_tree().expect("tree")).expect("find tree");
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").expect("signature");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
}

struct Fixture {
    _scratch: tempfile::TempDir,
    store: SqlStore,
    vault: MemoryVault,
    checkout: String,
    common: std::path::PathBuf,
    identity: String,
}

fn fixture() -> Result<Fixture> {
    let scratch = tempfile::tempdir().expect("scratch");
    let checkout = scratch.path().join("checkout");
    committed(&checkout);
    let common = checkout.join(".git").canonicalize().expect("common");
    let identity = repository_identity_from_directory(&common)?.as_str().to_owned();
    let data = scratch.path().join("data");
    std::fs::create_dir(&data).expect("data");
    Ok(Fixture {
        store: store::open_peer_sql_store(&data)?,
        vault: MemoryVault::default(),
        checkout: checkout.to_str().expect("path").to_owned(),
        common,
        identity,
        _scratch: scratch,
    })
}

impl Fixture {
    fn switch(&self, allowed: bool) -> Result<()> {
        set_agent_notes_allowed(&self.store, &self.common, allowed)
    }

    fn person_note(&self) -> Result<AuthoredCodeNote> {
        let draft = CodeNoteDraft {
            path: FILE.to_owned(),
            lines: line_range(Some(1), None),
            text: "person".to_owned(),
            agent: None,
            checked: None,
        };
        CodeNotes::new(&self.store, &self.checkout).add(&self.vault, draft)
    }

    fn stored(&self, id: &str) -> Result<String> {
        let notes = CodeNotes::new(&self.store, &self.checkout);
        let name = notes.list(&self.vault, None)?.document;
        let document = CodeNotesDocument::named(&name, store::fresh_team_document_peer()?)?;
        for change in store::list_team_changes(&self.store, &name)? {
            document.merge_stored(&change)?;
        }
        let held = document.notes()?.into_iter().find(|held| held.note.id == id);
        Ok(held.expect("stored note").note.text)
    }

    fn write(&self, agent: &str, request: AgentNoteRequest) -> Result<AuthoredCodeNote> {
        let writer = AgentNoteWriter {
            store: &self.store,
            repository_identity: &self.identity,
            worktree: &self.checkout,
            agent,
        };
        writer.write(&self.vault, request)
    }

    fn texts(&self) -> Result<Vec<String>> {
        let listing = CodeNotes::new(&self.store, &self.checkout).list(&self.vault, None)?;
        Ok(listing.notes.into_iter().map(|entry| entry.held.note.text).collect())
    }
}

fn add(text: &str) -> AgentNoteRequest {
    AgentNoteRequest::Add {
        path: FILE.to_owned(),
        line: Some(2),
        end_line: None,
        text: text.to_owned(),
    }
}

fn change(id: &str) -> AgentNoteRequest {
    AgentNoteRequest::Change { id: id.to_owned(), text: "changed".to_owned() }
}

fn remove(id: &str) -> AgentNoteRequest {
    AgentNoteRequest::Remove { id: id.to_owned() }
}

fn switched_off(outcome: Result<AuthoredCodeNote>) {
    assert!(matches!(outcome, Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })));
}

fn not_its_note(outcome: Result<AuthoredCodeNote>) {
    assert!(matches!(
        outcome,
        Err(Error::TeamDocument { reason: TeamDocumentRejection::UnknownNote })
    ));
}

#[test]
fn an_agent_writes_nothing_while_the_switch_is_off() -> Result<()> {
    let fixture = fixture()?;
    assert!(!show_agent_notes_allowed(&fixture.store, &fixture.common)?);
    switched_off(fixture.write(AGENT, add("first")));
    assert_eq!(fixture.texts()?, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_switch_turned_off_during_a_run_stops_the_next_write() -> Result<()> {
    let fixture = fixture()?;
    fixture.person_note()?;
    fixture.switch(true)?;
    let held = fixture.write(AGENT, add("first"))?;
    assert_eq!(held.note.agent.as_deref(), Some(AGENT));
    fixture.switch(false)?;
    switched_off(fixture.write(AGENT, add("second")));
    switched_off(fixture.write(AGENT, change(&held.note.id)));
    switched_off(fixture.write(AGENT, remove(&held.note.id)));
    let mut texts = fixture.texts()?;
    texts.sort();
    assert_eq!(texts, ["first", "person"]);
    Ok(())
}

#[test]
fn an_agent_changes_only_the_notes_of_its_own_run() -> Result<()> {
    let fixture = fixture()?;
    fixture.switch(true)?;
    let notes = CodeNotes::new(&fixture.store, &fixture.checkout);
    let person = fixture.person_note()?;
    let other = fixture.write(OTHER_AGENT, add("other run"))?;
    let own = fixture.write(AGENT, add("own run"))?;
    for id in [&person.note.id, &other.note.id] {
        not_its_note(fixture.write(AGENT, change(id)));
        not_its_note(fixture.write(AGENT, remove(id)));
    }
    notes.edit(&fixture.vault, &own.note.id, "rewritten by a person".to_owned())?;
    not_its_note(fixture.write(AGENT, change(&own.note.id)));
    not_its_note(fixture.write(AGENT, remove(&own.note.id)));
    let mut texts = fixture.texts()?;
    texts.sort();
    assert_eq!(texts, ["other run", "person", "rewritten by a person"]);
    Ok(())
}

#[test]
fn a_note_a_person_edited_keeps_the_mark_and_still_counts() -> Result<()> {
    let fixture = fixture()?;
    fixture.person_note()?;
    fixture.switch(true)?;
    let own = fixture.write(AGENT, add("own run"))?;
    let notes = CodeNotes::new(&fixture.store, &fixture.checkout);
    let edited = notes.edit(&fixture.vault, &own.note.id, "rewritten".to_owned())?;
    let mark = format!("{AGENT}, edited by a person");
    assert_eq!(edited.note.agent, Some(mark.clone()));
    let again = notes.edit(&fixture.vault, &own.note.id, "rewritten again".to_owned())?;
    assert_eq!(again.note.agent, Some(mark));
    for _ in 1..MAX_AGENT_RUN_NOTES {
        fixture.write(AGENT, add("more"))?;
    }
    assert!(matches!(
        fixture.write(AGENT, add("one too many")),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge })
    ));
    Ok(())
}

#[test]
fn the_stored_text_names_the_agent_for_older_builds() -> Result<()> {
    let fixture = fixture()?;
    let person = fixture.person_note()?;
    fixture.switch(true)?;
    let own = fixture.write(AGENT, add("own run"))?;
    assert_eq!(own.note.text, "own run");
    assert_eq!(fixture.stored(&own.note.id)?, format!("Written by an agent: {AGENT}\nown run"));
    assert_eq!(fixture.stored(&person.note.id)?, "person");
    let typed = format!("Written by an agent: {AGENT}\ntyped");
    let notes = CodeNotes::new(&fixture.store, &fixture.checkout);
    let held = notes.edit(&fixture.vault, &person.note.id, typed.clone())?;
    assert_eq!(held.note.text, typed);
    Ok(())
}

#[test]
fn an_agent_does_not_create_the_device_key() -> Result<()> {
    let fixture = fixture()?;
    fixture.switch(true)?;
    for request in [add("first"), change("unknown"), remove("unknown")] {
        assert!(matches!(
            fixture.write(AGENT, request),
            Err(Error::TeamDocument { reason: TeamDocumentRejection::NoNoteAuthor })
        ));
    }
    assert!(fixture.vault.read()?.is_none());
    Ok(())
}
