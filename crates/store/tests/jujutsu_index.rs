use std::path::{Path, PathBuf};

use store::jujutsu_index::{JUJUTSU_INDEX_FILES_KEPT, JUJUTSU_INDEXES_KEPT, JujutsuIndex};

const LINKS: &str = "links";

fn filled(data: &Path, repository: &str, files: usize) -> PathBuf {
    let index = JujutsuIndex::lease(data, Path::new(repository)).unwrap();
    let links = index.path().join(LINKS);
    std::fs::create_dir(&links).unwrap();
    for file in 0..files {
        std::fs::write(links.join(file.to_string()), "").unwrap();
    }
    index.path().to_owned()
}

#[test]
fn an_index_is_kept_until_it_is_full_forgotten_or_the_longest_unused() {
    let data = tempfile::tempdir().unwrap();
    let data = data.path();
    let first = filled(data, "/work/first", JUJUTSU_INDEX_FILES_KEPT);
    let other = filled(data, "/work/other", 1);

    let held = JujutsuIndex::lease(data, Path::new("/work/first")).unwrap();
    std::fs::write(first.join(LINKS).join("one more"), "").unwrap();
    drop(JujutsuIndex::lease(data, Path::new("/work/first")).unwrap());
    JujutsuIndex::forget(data, Path::new("/work/first")).unwrap();
    assert!(first.join(LINKS).exists());
    drop(held);
    drop(JujutsuIndex::lease(data, Path::new("/work/first")).unwrap());
    assert!(first.exists() && !first.join(LINKS).exists());

    JujutsuIndex::forget(data, Path::new("/work/first")).unwrap();
    JujutsuIndex::forget(data, Path::new("/work/never")).unwrap();
    assert!(!first.exists() && other.join(LINKS).exists());

    for repository in 0..JUJUTSU_INDEXES_KEPT {
        filled(data, &format!("/work/{repository}"), 1);
    }
    assert!(!other.exists());
    let left = std::fs::read_dir(other.parent().unwrap()).unwrap();
    let indexes = left.filter(|entry| entry.as_ref().unwrap().path().is_dir());
    assert_eq!(indexes.count(), JUJUTSU_INDEXES_KEPT);
}
