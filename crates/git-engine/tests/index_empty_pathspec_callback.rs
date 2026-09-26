use std::path::Path;

use git2::{IndexAddOption, Repository};
use tempfile::TempDir;

const FILE_PATH: &str = "tracked.txt";
const INITIAL_CONTENT: &str = "initial\n";
const UPDATED_CONTENT: &str = "updated content\n";
const EXPECTED_MATCH_COUNT: usize = 1;

fn repository_with_file() -> (TempDir, Repository) {
    let directory = TempDir::new().expect("create temporary directory");
    let repository = Repository::init(directory.path()).expect("initialize repository");
    std::fs::write(directory.path().join(FILE_PATH), INITIAL_CONTENT).expect("write fixture file");
    (directory, repository)
}

fn assert_empty_pathspec_matches(matches: &[(std::path::PathBuf, Vec<u8>)]) {
    assert!(matches.len() >= EXPECTED_MATCH_COUNT);
    assert_eq!(matches.len(), EXPECTED_MATCH_COUNT);
    assert_eq!(matches[0].0, Path::new(FILE_PATH));
    assert!(matches[0].1.is_empty());
}

#[test]
fn add_all_callback_accepts_empty_pathspec() {
    let (_directory, repository) = repository_with_file();
    let mut index = repository.index().expect("open index");
    let mut matches = Vec::new();

    index
        .add_all(
            std::iter::empty::<&str>(),
            IndexAddOption::DEFAULT,
            Some(&mut |path: &Path, matched: &[u8]| {
                matches.push((path.to_path_buf(), matched.to_vec()));
                0
            }),
        )
        .expect("add all files");

    assert_empty_pathspec_matches(&matches);
    assert!(index.get_path(Path::new(FILE_PATH), 0).is_some());
}

#[test]
fn update_all_callback_accepts_empty_pathspec() {
    let (directory, repository) = repository_with_file();
    let mut index = repository.index().expect("open index");
    index.add_path(Path::new(FILE_PATH)).expect("stage initial file");
    std::fs::write(directory.path().join(FILE_PATH), UPDATED_CONTENT).expect("update fixture file");
    let mut matches = Vec::new();

    index
        .update_all(
            std::iter::empty::<&str>(),
            Some(&mut |path: &Path, matched: &[u8]| {
                matches.push((path.to_path_buf(), matched.to_vec()));
                0
            }),
        )
        .expect("update all files");

    assert_empty_pathspec_matches(&matches);
    let entry = index.get_path(Path::new(FILE_PATH), 0).expect("updated file remains indexed");
    let blob = repository.find_blob(entry.id).expect("read updated blob");
    assert_eq!(blob.content(), UPDATED_CONTENT.as_bytes());
}

#[test]
fn remove_all_callback_accepts_empty_pathspec() {
    let (_directory, repository) = repository_with_file();
    let mut index = repository.index().expect("open index");
    index.add_path(Path::new(FILE_PATH)).expect("stage initial file");
    let mut matches = Vec::new();

    index
        .remove_all(
            std::iter::empty::<&str>(),
            Some(&mut |path: &Path, matched: &[u8]| {
                matches.push((path.to_path_buf(), matched.to_vec()));
                0
            }),
        )
        .expect("remove all files");

    assert_empty_pathspec_matches(&matches);
    assert!(index.get_path(Path::new(FILE_PATH), 0).is_none());
}
