use std::{collections::BTreeSet, fs, path::Path, process::Command};

use git_engine::{get_diff, get_repository_status};
use git2::{FileMode, Repository, Signature};

const FILTER_NAME: &str = "upper";
const CLEAN_COMMAND: &str = "tr a-z A-Z";
const ATTRIBUTES_FILE: &str = ".gitattributes";
const ATTRIBUTES: &str = "*.txt filter=upper\n";
const CLEAN_EQUIVALENT_FILE: &str = "equivalent.txt";
const CLEAN_EQUIVALENT_WORKTREE: &str = "hello\n";
const CLEAN_EQUIVALENT_BLOB: &str = "HELLO\n";
const CLEAN_DIFFERENT_FILE: &str = "different.txt";
const CLEAN_DIFFERENT_WORKTREE: &str = "worlds\n";
const CLEAN_DIFFERENT_BLOB: &str = "WORLD\n";

fn filtered_repository(directory: &Path) {
    let repository = Repository::init(directory).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str(&format!("filter.{FILTER_NAME}.clean"), CLEAN_COMMAND).unwrap();
    config.set_str(&format!("filter.{FILTER_NAME}.required"), "true").unwrap();
    let attributes = repository.blob(ATTRIBUTES.as_bytes()).unwrap();
    let equivalent = repository.blob(CLEAN_EQUIVALENT_BLOB.as_bytes()).unwrap();
    let different = repository.blob(CLEAN_DIFFERENT_BLOB.as_bytes()).unwrap();
    let mut builder = repository.treebuilder(None).unwrap();
    builder.insert(ATTRIBUTES_FILE, attributes, FileMode::Blob.into()).unwrap();
    builder.insert(CLEAN_EQUIVALENT_FILE, equivalent, FileMode::Blob.into()).unwrap();
    builder.insert(CLEAN_DIFFERENT_FILE, different, FileMode::Blob.into()).unwrap();
    let tree = repository.find_tree(builder.write().unwrap()).unwrap();
    let signature = Signature::now("Filter fixture", "filter@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "seed", &tree, &[]).unwrap();
    let mut index = repository.index().unwrap();
    index.read_tree(&tree).unwrap();
    index.write().unwrap();
    fs::write(directory.join(ATTRIBUTES_FILE), ATTRIBUTES).unwrap();
    fs::write(directory.join(CLEAN_EQUIVALENT_FILE), CLEAN_EQUIVALENT_WORKTREE).unwrap();
    fs::write(directory.join(CLEAN_DIFFERENT_FILE), CLEAN_DIFFERENT_WORKTREE).unwrap();
}

fn stock_dirty_paths(directory: &Path) -> BTreeSet<String> {
    let output = Command::new("git")
        .args(["-c", "core.fsmonitor=false", "status", "--porcelain", "--untracked-files=no"])
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(|line| line[3..].to_owned()).collect()
}

#[test]
fn clean_filter_decides_dirtiness_exactly_as_stock_git_reports_it() {
    let directory = tempfile::tempdir().unwrap();
    filtered_repository(directory.path());
    let path = directory.path().to_str().unwrap();
    let stock = stock_dirty_paths(directory.path());
    assert!(!stock.is_empty());
    assert!(stock.contains(CLEAN_DIFFERENT_FILE));
    assert!(!stock.contains(CLEAN_EQUIVALENT_FILE));

    let reported: BTreeSet<String> =
        get_repository_status(path).unwrap().entries.into_iter().map(|entry| entry.path).collect();
    assert_eq!(reported, stock);

    let diffed: BTreeSet<String> = get_diff(path, &shared_types::DiffTarget::WorkdirToIndex)
        .unwrap()
        .into_iter()
        .filter_map(|file| file.new_path)
        .collect();
    assert_eq!(diffed, stock);
}
