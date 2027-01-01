use std::path::Path;

use crate::fixture::Fixture;
use engine_jujutsu::{
    JujutsuBookmarkChange, JujutsuChange, JujutsuChanged, JujutsuExchange, JujutsuRepository,
};
use jj_lib::object_id::ObjectId as _;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::CommitIdentity;

const NOTE: &str = "note";
const OPERATIONS: &str = ".jj/repo/op_store/operations";
const LOCAL: &str = "refs/heads/";

fn identity() -> CommitIdentity {
    CommitIdentity { name: "Ada".to_owned(), email: "ada@example.com".to_owned() }
}

fn write(root: &Path, change: JujutsuBookmarkChange) -> Result<JujutsuChanged, Error> {
    let change = JujutsuChange::Bookmark(change);
    JujutsuRepository::open_to_write(root, Some(&identity()))?.change(&change, &|| Ok(()))
}

fn create(root: &Path, name: &str, revision: &str) -> Result<JujutsuChanged, Error> {
    let (name, revision) = (name.to_owned(), revision.to_owned());
    write(root, JujutsuBookmarkChange::Create { name, revision })
}

fn operations(root: &Path) -> usize {
    std::fs::read_dir(root.join(OPERATIONS)).unwrap().count()
}

fn bookmarks(root: &Path) -> Vec<(String, String)> {
    let index = tempfile::tempdir().unwrap();
    let repository = JujutsuRepository::open(root, index.path()).unwrap();
    let references = repository.references(&|| Ok(())).unwrap();
    let named = references.into_iter().filter(|found| found.branch.full_name.starts_with(LOCAL));
    named.map(|found| (found.branch.name, found.branch.target_sha)).collect()
}

fn require_in_git(root: &Path, held: &[(String, String)]) {
    for (name, target) in held {
        let reference = root.join(".git").join(LOCAL).join(name);
        assert_eq!(std::fs::read_to_string(reference).unwrap().trim(), target, "{name}");
    }
    let listed = std::fs::read_dir(root.join(".git").join(LOCAL)).map_or(0, Iterator::count);
    assert_eq!(listed, held.len());
}

#[test]
fn each_bookmark_change_is_one_operation_and_git_names_the_same_commit() {
    for visible in [true, false] {
        let mut fixture =
            if visible { Fixture::beside_git() } else { Fixture::without_visible_git() };
        fixture.write(NOTE, "one\n");
        let first = fixture.commit("First").id().hex();
        fixture.write(NOTE, "two\n");
        let second = fixture.commit("Second").id().hex();
        let root = fixture.root();
        let named = |name: &str, target: &str| vec![(name.to_owned(), target.to_owned())];
        let expected = Some(first.clone());
        let steps = [
            (
                JujutsuBookmarkChange::Create { name: "topic".to_owned(), revision: first.clone() },
                named("topic", &first),
            ),
            (
                JujutsuBookmarkChange::Move {
                    name: "topic".to_owned(),
                    revision: second.clone(),
                    expected: expected.clone(),
                },
                named("topic", &second),
            ),
            (
                JujutsuBookmarkChange::Rename { from: "topic".to_owned(), to: "other".to_owned() },
                named("other", &second),
            ),
            (
                JujutsuBookmarkChange::Delete { name: "other".to_owned(), expected: Some(second) },
                Vec::new(),
            ),
        ];
        assert_eq!(steps.len(), 4);
        for (change, held) in steps {
            let before = operations(root);
            write(root, change.clone()).unwrap();
            assert_eq!(operations(root), before + 1, "{change:?}");
            assert_eq!(bookmarks(root), held, "{change:?}");
            if visible {
                require_in_git(root, &held);
            }
            assert_eq!(std::fs::read_to_string(root.join(NOTE)).unwrap(), "two\n");
        }
    }
}

#[test]
fn a_bookmark_that_exists_moved_or_has_no_git_name_stays_as_it_is() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First").id().hex();
    fixture.write(NOTE, "two\n");
    let second = fixture.commit("Second").id().hex();
    let root = fixture.root();
    create(root, "topic", &second).unwrap();
    let before = (operations(root), bookmarks(root));

    let again = create(root, "topic", &first);
    assert!(matches!(again, Err(Error::BranchMutationRefused { .. })));
    let (name, revision) = ("topic".to_owned(), first.clone());
    let back = JujutsuBookmarkChange::Move { name, revision, expected: None };
    assert!(matches!(write(root, back), Err(Error::BranchFastForwardRefused { .. })));
    let (name, expected) = ("topic".to_owned(), Some(first.clone()));
    let stale = JujutsuBookmarkChange::Delete { name, expected };
    assert!(matches!(write(root, stale), Err(Error::BranchMutationRefused { .. })));
    let invalid = create(root, "a..b", &first);
    assert!(matches!(
        invalid,
        Err(Error::Jujutsu { refusal: JujutsuRefusal::BookmarkNotInGit, .. })
    ));
    assert_eq!((operations(root), bookmarks(root)), before);
}

#[test]
fn a_bookmark_keeps_its_name_when_git_cannot_take_the_new_one() {
    for refused in ["feature", "a b"] {
        let mut fixture = Fixture::beside_git();
        fixture.write(NOTE, "one\n");
        let first = fixture.commit("First").id().hex();
        let root = fixture.root();
        create(root, "old", &first).unwrap();
        create(root, "feature/x", &first).unwrap();
        let (from, to) = ("old".to_owned(), refused.to_owned());
        assert!(matches!(
            write(root, JujutsuBookmarkChange::Rename { from, to }),
            Err(Error::Jujutsu { refusal: JujutsuRefusal::BookmarkNotInGit, .. })
        ));
        create(root, "later", &first).unwrap();
        let held = ["feature/x", "later", "old"].map(|name| (name.to_owned(), first.clone()));
        assert_eq!(bookmarks(root), held);
        let reference = root.join(".git/refs/heads/old");
        assert_eq!(std::fs::read_to_string(reference).unwrap().trim(), first);
    }
}

#[test]
fn a_followed_bookmark_takes_a_name_below_its_old_one_and_follows_nothing_more() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    fixture.bookmark("a..b", &first);
    let first = first.id().hex();
    let root = fixture.root();
    create(root, "topic", &first).unwrap();
    let remote = root.join(".git/refs/remotes/origin");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::write(remote.join("topic"), format!("{first}\n")).unwrap();
    let exchange = || {
        let repository = JujutsuRepository::open_to_write(root, None).unwrap();
        repository.exchange_references(JujutsuExchange::Everything).unwrap().1
    };
    assert_eq!(exchange(), ["a..b"]);
    let (name, remote) = ("topic".to_owned(), "origin".to_owned());
    write(root, JujutsuBookmarkChange::Track { name, remote }).unwrap();

    let (from, to) = ("topic".to_owned(), "topic/x".to_owned());
    write(root, JujutsuBookmarkChange::Rename { from, to }).unwrap();
    let held = [("a..b".to_owned(), first.clone()), ("topic/x".to_owned(), first.clone())];
    assert_eq!(bookmarks(root), held);
    let reference = root.join(".git/refs/heads/topic/x");
    assert_eq!(std::fs::read_to_string(reference).unwrap().trim(), first);
    let index = tempfile::tempdir().unwrap();
    let references =
        JujutsuRepository::open(root, index.path()).unwrap().references(&|| Ok(())).unwrap();
    assert!(references.iter().any(|found| found.branch.full_name == "refs/remotes/origin/topic"));
    assert!(references.iter().all(|found| found.branch.upstream.is_none()));
}

#[test]
fn a_branch_moved_in_git_leaves_its_old_commit_named_in_the_history() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    let side = fixture.commit_on(&[&first], &[&first]).id().hex();
    let root = fixture.root();
    create(root, "topic", &side).unwrap();
    let unnamed = || {
        let index = tempfile::tempdir().unwrap();
        let repository = JujutsuRepository::open(root, index.path()).unwrap();
        repository.heads_without_reference().unwrap()
    };
    assert!(!unnamed().contains(&side));
    std::fs::write(root.join(".git/refs/heads/topic"), format!("{}\n", first.id().hex())).unwrap();
    assert!(unnamed().contains(&side));

    let repository = JujutsuRepository::open_to_write(root, None).unwrap();
    repository.exchange_references(JujutsuExchange::Everything).unwrap();
    assert_eq!(bookmarks(root), [("topic".to_owned(), first.id().hex())]);
    assert!(unnamed().contains(&side));
}
