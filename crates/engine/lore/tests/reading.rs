mod fixture;

use engine_lore::{LoreFileAction, LorePosition, LoreWork, changed_files, file_contents, history};
use fixture::Fixture;
use shared_errors::{Error, LoreRefusal};

#[test]
fn history_changes_and_contents_come_from_the_local_store() {
    let mut fixture = Fixture::new();
    let large = vec![b'x'; 2000];
    let first =
        fixture.revision(1, [0; 32], &[("keep", b"same".as_slice()), ("old", b"one".as_slice())]);
    let second =
        fixture.revision(2, first, &[("keep", b"same".as_slice()), ("new", large.as_slice())]);
    fixture.commit(&second);

    let listed = history(fixture.root(), None, 10, &|| Ok(())).unwrap();
    let numbers: Vec<u64> = listed.revisions.iter().map(|found| found.number).collect();
    assert_eq!(numbers, [2, 1]);
    assert_eq!(listed.revisions[0].message.as_deref(), Some("revision 2"));
    assert!(listed.awaited.is_empty());

    let id = &listed.revisions[0].id;
    let changes = changed_files(fixture.root(), id, &|| Ok(())).unwrap();
    let actions: Vec<_> =
        changes.files.iter().map(|file| (file.path.as_str(), file.action)).collect();
    assert_eq!(actions, [("new", LoreFileAction::Added), ("old", LoreFileAction::Deleted)]);

    let contents = file_contents(fixture.root(), id, "new", &|| Ok(())).unwrap();
    assert_eq!(contents.before, None);
    assert_eq!(contents.after, Some(large));
}

#[test]
fn a_parent_that_is_not_here_is_a_marked_revision() {
    let mut fixture = Fixture::new();
    let first = fixture.revision(1, [0; 32], &[]);
    let metadata = fixture.metadata(b"merge");
    let merge = fixture.merged(2, [first, [9; 32]], [0; 32], metadata);
    fixture.commit(&merge);

    let listed = history(fixture.root(), None, 10, &|| Ok(())).unwrap();

    let damaged: Vec<bool> = listed.revisions.iter().map(|one| one.damage.is_some()).collect();
    assert_eq!(damaged, [false, false, true]);
    assert!(listed.awaited.is_empty());
}

#[test]
fn a_parent_that_is_not_older_is_refused() {
    let mut fixture = Fixture::new();
    let first = fixture.revision(2, [0; 32], &[]);
    let second = fixture.revision(2, first, &[]);
    fixture.commit(&second);

    assert!(history(fixture.root(), None, 10, &|| Ok(())).is_err());
}

#[test]
fn work_cut_short_says_what_it_left_behind() {
    let mut fixture = Fixture::new();
    let first = fixture.revision(1, [0; 32], &[]);
    let second = fixture.revision(2, first, &[]);
    fixture.commit(&first);
    let read = |fixture: &Fixture| LorePosition::read(fixture.root(), &|| Ok(())).unwrap();
    let before = read(&fixture);
    let told = |work, after: &LorePosition| match before.clone().cut_short(
        work,
        after.clone(),
        "ended".to_owned(),
    ) {
        Error::Lore { refusal, detail } => (refusal, detail),
        other => panic!("{other:?}"),
    };
    let revision = blake3::Hash::from_bytes(second).to_hex().to_string();
    let ended = || "ended".to_owned();

    assert_eq!(told(LoreWork::Staging, &before), (LoreRefusal::NothingChanged, ended()));
    assert_eq!(told(LoreWork::Commit, &before), (LoreRefusal::NothingChanged, ended()));
    assert_eq!(told(LoreWork::Discard, &before), (LoreRefusal::DiscardUnfinished, ended()));
    fixture.anchor("anchor-staged", &second);
    let after = read(&fixture);
    assert_eq!(told(LoreWork::Staging, &after), (LoreRefusal::StagingUnfinished, ended()));
    fixture.anchor("anchor-committing", &second);
    let after = read(&fixture);
    assert_eq!(told(LoreWork::Commit, &after), (LoreRefusal::CommitUnsettled, revision.clone()));
    fixture.commit(&second);
    let after = read(&fixture);
    assert_eq!(told(LoreWork::Commit, &after), (LoreRefusal::CommitWritten, revision));
}
