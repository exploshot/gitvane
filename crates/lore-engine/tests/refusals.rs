mod fixture;

use std::fmt::Debug;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use fixture::{Fixture, bucket_path};
use shared_errors::{Error, LoreRefusal};

const DISK_BLOCK_BYTES: u64 = 512;
const SMALL_ON_DISK: u64 = 4 * 1024 * 1024;
const BUCKET_LIMIT: u64 = 64 * 1024 * 1024;

fn refusal<T: Debug>(outcome: Result<T, Error>) -> LoreRefusal {
    match outcome {
        Err(Error::Lore { refusal, .. }) => refusal,
        other => panic!("{other:?}"),
    }
}

fn refusal_of(root: &Path) -> LoreRefusal {
    refusal(lore_engine::history(root, 1))
}

fn name_of(hash: &[u8; 32]) -> String {
    blake3::Hash::from_bytes(*hash).to_hex().to_string()
}

fn bytes_on_disk(path: &Path) -> u64 {
    let metadata = std::fs::metadata(path).unwrap();
    let own = metadata.blocks() * DISK_BLOCK_BYTES;
    if !metadata.is_dir() {
        return own;
    }
    let inside = std::fs::read_dir(path).unwrap();
    own + inside.map(|entry| bytes_on_disk(&entry.unwrap().path())).sum::<u64>()
}

fn file_in_single_bytes(fixture: &mut Fixture, letter: [u8; 32], count: usize) -> String {
    let parts: Vec<_> = (0..count).map(|start| (letter, start)).collect();
    let content = fixture.list(&parts, count);
    let tree = fixture.tree(&[("a", content)]);
    let metadata = fixture.metadata(b"single bytes");
    name_of(&fixture.state(1, [0; 32], tree, metadata))
}

fn damage_packfiles(root: &Path) {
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

#[test]
fn content_cut_into_single_bytes_is_too_large() {
    let mut fixture = Fixture::new();
    let letter = fixture.store(b"x");
    let few = file_in_single_bytes(&mut fixture, letter, 4096);
    let many = file_in_single_bytes(&mut fixture, letter, 4097);

    let read = lore_engine::file_at(fixture.root(), &few, "a").unwrap();
    assert_eq!(read, vec![b'x'; 4096]);
    let refused = lore_engine::file_at(fixture.root(), &many, "a");
    assert_eq!(refusal(refused), LoreRefusal::TooLarge);
}

#[test]
fn fragments_that_each_need_a_huge_bucket_are_too_large() {
    let mut fixture = Fixture::new();
    let letter = fixture.store(b"x");
    let revision = file_in_single_bytes(&mut fixture, letter, 100);
    assert!(lore_engine::file_at(fixture.root(), &revision, "a").is_ok());
    let bucket = fixture.root().join(bucket_path(&letter));
    let bucket = std::fs::OpenOptions::new().write(true).open(bucket).unwrap();
    bucket.set_len(BUCKET_LIMIT).unwrap();

    assert!(bytes_on_disk(fixture.root()) < SMALL_ON_DISK);
    let refused = lore_engine::file_at(fixture.root(), &revision, "a");
    assert_eq!(refusal(refused), LoreRefusal::TooLarge);
}
