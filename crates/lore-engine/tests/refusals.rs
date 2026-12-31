mod fixture;

use fixture::Fixture;
use shared_errors::{Error, LoreRefusal};

fn refusal_of(root: &std::path::Path) -> LoreRefusal {
    match lore_engine::history(root, 1) {
        Err(Error::Lore { refusal, .. }) => refusal,
        other => panic!("{other:?}"),
    }
}

fn damage_packfiles(root: &std::path::Path) {
    let index = root.join(".lore/immutable/index");
    for group in std::fs::read_dir(index).unwrap() {
        let pack = group.unwrap().path().join("1");
        let length = std::fs::metadata(&pack).unwrap().len();
        std::fs::write(pack, vec![0xFF; usize::try_from(length).unwrap()]).unwrap();
    }
}

#[test]
fn a_folder_without_a_lore_directory_is_unreadable() {
    let fixture = tempfile::tempdir().unwrap();

    assert_eq!(refusal_of(fixture.path()), LoreRefusal::Unreadable);
}

#[test]
fn an_instance_without_its_local_store_is_not_on_this_computer() {
    let fixture = tempfile::tempdir().unwrap();
    let control = fixture.path().join(".lore");
    std::fs::create_dir(&control).unwrap();
    std::fs::write(control.join("id"), [1_u8; 16]).unwrap();

    assert_eq!(refusal_of(fixture.path()), LoreRefusal::NotOnThisComputer);
    assert!(!control.join("immutable").exists());
}

#[test]
fn a_shared_store_is_named() {
    let fixture = Fixture::new();
    fixture.write(".lore/config.toml", b"[shared_store_to_use]\nuse_shared_store = true\n");

    assert_eq!(refusal_of(fixture.root()), LoreRefusal::SharedStore);
}

#[test]
fn a_fragment_that_does_not_match_its_hash_is_unreadable() {
    let mut fixture = Fixture::new();
    let revision = fixture.revision(1, [0; 32], &[("a.txt", b"one".as_slice())]);
    fixture.commit(&revision);
    damage_packfiles(fixture.root());

    assert_eq!(refusal_of(fixture.root()), LoreRefusal::Unreadable);
}

#[test]
fn a_revision_that_is_not_stored_is_not_on_this_computer() {
    let mut fixture = Fixture::new();
    fixture.commit(&[7; 32]);

    assert_eq!(refusal_of(fixture.root()), LoreRefusal::NotOnThisComputer);
}
