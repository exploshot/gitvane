mod fixture;

use std::fmt::Debug;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use fixture::{Fixture, Node, bucket_path};
use shared_errors::{Error, LoreRefusal};

const DISK_BLOCK_BYTES: u64 = 512;
const SMALL_ON_DISK: u64 = 4 * 1024 * 1024;
const BUCKET_LIMIT: u64 = 64 * 1024 * 1024;
const NAME_TABLE_LIMIT: usize = 4 * 1024 * 1024;
const NAME_LIMIT: u32 = 1000;
const BLOCK_NODES: u32 = 512;
const HOLE: [u8; 32] = [0; 32];

fn refusal<T: Debug>(outcome: Result<T, Error>) -> LoreRefusal {
    match outcome {
        Err(Error::Lore { refusal, .. }) => refusal,
        other => panic!("{other:?}"),
    }
}

fn refusal_of(root: &Path) -> LoreRefusal {
    refusal(engine_lore::history(root, None, 1, &|| Ok(())))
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
        let pack = group.unwrap().path().join("pack/1");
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

    let read = engine_lore::file_at(fixture.root(), &few, "a", &|| Ok(())).unwrap();
    assert_eq!(read, vec![b'x'; 4096]);
    let refused = engine_lore::file_at(fixture.root(), &many, "a", &|| Ok(()));
    assert_eq!(refusal(refused), LoreRefusal::TooLarge);
}

#[test]
fn fragments_that_each_need_a_huge_bucket_are_too_large() {
    let mut fixture = Fixture::new();
    let letter = fixture.store(b"x");
    let revision = file_in_single_bytes(&mut fixture, letter, 100);
    assert!(engine_lore::file_at(fixture.root(), &revision, "a", &|| Ok(())).is_ok());
    let bucket = fixture.root().join(bucket_path(&letter));
    let bucket = std::fs::OpenOptions::new().write(true).open(bucket).unwrap();
    bucket.set_len(BUCKET_LIMIT).unwrap();

    assert!(bytes_on_disk(fixture.root()) < SMALL_ON_DISK);
    let refused = engine_lore::file_at(fixture.root(), &revision, "a", &|| Ok(()));
    assert_eq!(refusal(refused), LoreRefusal::TooLarge);
}

fn assert_tree_is_too_large(
    fixture: &mut Fixture,
    nodes: &[Node],
    names: &[u8; 32],
    blocks: usize,
) {
    let block = fixture.block(nodes, names);
    let tree = fixture.tree_of(&vec![block; blocks]);
    let metadata = fixture.metadata(b"tree");
    let revision = name_of(&fixture.state(1, [0; 32], tree, metadata));

    assert!(bytes_on_disk(fixture.root()) < SMALL_ON_DISK);
    let refused = engine_lore::changed_files(fixture.root(), &revision, &|| Ok(()));
    assert_eq!(refusal(refused), LoreRefusal::TooLarge);
}

#[test]
fn a_name_table_shared_by_many_blocks_is_too_large() {
    let mut fixture = Fixture::new();
    let content = fixture.store(b"x");
    let name = fixture.store(b"name");
    let names = fixture.list(&[(name, 0), (HOLE, 4)], NAME_TABLE_LIMIT);
    let blocks = 32;
    let nodes: Vec<Node> = (0..blocks)
        .map(|slot| {
            let next = if slot + 1 < blocks { (slot + 1) * (BLOCK_NODES + 1) } else { 0 };
            let (child, sibling) = if slot == 0 { (next, 0) } else { (0, next) };
            Node { file: slot > 0, child, sibling, name: [0, 4], content, ..Node::default() }
        })
        .collect();

    assert_tree_is_too_large(&mut fixture, &nodes, &names, blocks as usize);
}

#[test]
fn long_paths_in_a_deep_tree_are_too_large() {
    let mut fixture = Fixture::new();
    let content = fixture.store(b"x");
    let names = fixture.store(&[b'n'; NAME_LIMIT as usize]);
    let folders = 200;
    let nodes: Vec<Node> = (0..BLOCK_NODES)
        .map(|slot| {
            let next = if slot + 1 < BLOCK_NODES { slot + 1 } else { 0 };
            let (child, sibling) = if slot < folders { (next, 0) } else { (0, next) };
            Node {
                file: slot >= folders,
                child,
                sibling,
                name: [0, NAME_LIMIT],
                content,
                ..Node::default()
            }
        })
        .collect();

    assert_tree_is_too_large(&mut fixture, &nodes, &names, 1);
}

#[test]
fn a_long_message_shared_by_many_revisions_is_too_large() {
    let mut fixture = Fixture::new();
    let metadata = fixture.metadata(&[0xFF; 60_000]);
    let revision =
        (1..=120).fold([0; 32], |parent, number| fixture.state(number, parent, [0; 32], metadata));
    fixture.commit(&revision);

    assert!(bytes_on_disk(fixture.root()) < SMALL_ON_DISK);
    assert!(engine_lore::history(fixture.root(), None, 1, &|| Ok(())).is_ok());
    let refused =
        engine_lore::history(fixture.root(), None, engine_lore::MAX_HISTORY_REVISIONS, &|| Ok(()));
    assert_eq!(refusal(refused), LoreRefusal::TooLarge);
}

#[test]
fn metadata_above_its_limit_is_too_large() {
    let mut fixture = Fixture::new();
    let metadata = fixture.metadata(&[b'm'; 64 * 1024]);
    let revision = fixture.state(1, [0; 32], [0; 32], metadata);
    fixture.commit(&revision);

    assert_eq!(refusal_of(fixture.root()), LoreRefusal::TooLarge);
}

#[test]
fn old_sides_beside_unreadable_new_ones_use_up_the_limit() {
    let mut fixture = Fixture::new();
    let limit = usize::try_from(engine_lore::MAX_FILE_BYTES).unwrap();
    let large = fixture.list(&[(HOLE, 0)], limit);
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let metadata = fixture.metadata(b"sides");
    let old = fixture.tree(&names.map(|name| (name, large)));
    let new = fixture.tree(&names.map(|name| (name, [7; 32])));
    let parent = fixture.state(1, [0; 32], old, metadata);
    let revision = fixture.state(2, parent, new, metadata);

    let changes =
        engine_lore::file_changes(fixture.root(), &name_of(&revision), &|| Ok(())).unwrap();
    let refusals: Vec<_> =
        changes.files.into_iter().map(|change| refusal(change.contents)).collect();
    let filling = usize::try_from(engine_lore::MAX_REVISION_BYTES).unwrap() / limit - 1;
    assert!(filling + 1 < names.len());
    assert!(refusals[..filling].iter().all(|found| *found == LoreRefusal::NotOnThisComputer));
    assert!(refusals[filling..].iter().all(|found| *found == LoreRefusal::TooLarge));
}

#[test]
fn a_cancelled_read_stops() {
    let mut fixture = Fixture::new();
    let revision = fixture.revision(1, [0; 32], &[("a.txt", b"one".as_slice())]);
    let cancelled = || Err(Error::HistoryIndexCancelled);

    let stopped = engine_lore::file_changes(fixture.root(), &name_of(&revision), &cancelled);
    assert!(matches!(stopped, Err(Error::HistoryIndexCancelled)));
}
