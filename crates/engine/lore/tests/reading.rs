mod fixture;

use engine_lore::{
    LoreFileAction, LoreLink, LorePosition, LoreWork, changed_files, file_contents, history, links,
};
use fixture::{Fixture, Node};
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
fn a_linked_repository_is_listed_with_its_target_and_its_pin() {
    let mut fixture = Fixture::new();
    assert!(links(fixture.root(), None, &|| Ok(())).unwrap().is_empty());
    let names = fixture.store(b"filelib");
    let nodes = [
        Node { child: 1, ..Node::default() },
        Node { file: true, sibling: 2, name: [0, 4], ..Node::default() },
        Node { child: 3, name: [4, 3], ..Node::default() },
        Node {
            link: true,
            child: 7,
            name: [4, 3],
            content: [8; 32],
            id: [9; 16],
            ..Node::default()
        },
    ];
    let block = fixture.block(&nodes, &names);
    let (tree, metadata) = (fixture.tree_of(&[block]), fixture.metadata(b"link"));
    let revision = fixture.state(1, [0; 32], tree, metadata);
    fixture.commit(&revision);

    let linked =
        LoreLink { path: "lib/lib".to_owned(), repository: [9; 16], revision: [8; 32], folder: 7 };
    let found = links(fixture.root(), None, &|| Ok(())).unwrap();
    assert_eq!(found.into_iter().collect::<Vec<_>>(), [linked]);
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
    let third = fixture.revision(3, second, &[]);
    fixture.commit(&first);
    let before = LorePosition::read(fixture.root(), &|| Ok(())).unwrap();
    let commit = LoreWork::Commit { message: "revision 2".to_owned() };
    let told = |fixture: &Fixture, work: &LoreWork| match before.clone().cut_short(
        fixture.root(),
        work,
        "ended",
        &|| Ok(()),
    ) {
        Ok(written) => Ok(written.id),
        Err(Error::Lore { refusal, .. }) => Err(refusal),
        Err(other) => panic!("{other:?}"),
    };

    assert_eq!(told(&fixture, &LoreWork::Staging), Err(LoreRefusal::NothingChanged));
    assert_eq!(told(&fixture, &commit), Err(LoreRefusal::NothingChanged));
    assert_eq!(told(&fixture, &LoreWork::Discard), Err(LoreRefusal::DiscardUnfinished));
    fixture.anchor("anchor-staged", &second);
    assert_eq!(told(&fixture, &LoreWork::Staging), Err(LoreRefusal::StagingUnfinished));
    fixture.anchor("anchor-committing", &second);
    assert_eq!(told(&fixture, &commit), Err(LoreRefusal::CommitUnsettled));
    fixture.commit(&second);
    let written = blake3::Hash::from_bytes(second).to_hex().to_string();
    assert_eq!(told(&fixture, &commit), Ok(written));
    let other = LoreWork::Commit { message: "another message".to_owned() };
    assert_eq!(told(&fixture, &other), Err(LoreRefusal::HistoryMoved));
    fixture.commit(&third);
    let same_message = LoreWork::Commit { message: "revision 3".to_owned() };
    assert_eq!(told(&fixture, &same_message), Err(LoreRefusal::HistoryMoved));

    std::fs::remove_dir_all(fixture.root().join(".lore")).unwrap();
    for work in [&LoreWork::Staging, &commit] {
        assert_eq!(told(&fixture, work), Err(LoreRefusal::OutcomeUnknown));
    }
    assert_eq!(told(&fixture, &LoreWork::Discard), Err(LoreRefusal::DiscardUnfinished));
}
