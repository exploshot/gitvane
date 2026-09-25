use std::{fs, path::Path, process::Command};

use git2::{Oid, Repository};
use serde_json::Value;
use tempfile::TempDir;

const SMALL_COMMITS: usize = 8;
const SMALL_FILES: usize = 600;
const MEDIUM_COMMITS: usize = 10_000;
const MEDIUM_BRANCHES: usize = 50;
const LARGE_MINIMUM_COMMITS: usize = 1_186_094;
const MAIN_REF: &str = "refs/heads/main";
const MANIFEST_FILE: &str = "gitvane-e2e-fixture.json";

fn fixture(command: &str, source: Option<&Path>, destination: &Path) -> Value {
    let mut invocation = Command::new(env!("CARGO_BIN_EXE_e2e_fixtures"));
    invocation.arg(command);
    if let Some(source) = source {
        invocation.arg(source);
    }
    let output = invocation.arg(destination).output().expect("run fixture generator");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("fixture JSON")
}

fn reachable_commits(repository: &Repository) -> usize {
    let mut walk = repository.revwalk().expect("revwalk");
    let references = repository.references().expect("references");
    let mut reference_population = 0usize;
    for reference in references {
        let reference = reference.expect("reference");
        let name = reference.name().expect("UTF-8 reference name");
        walk.push_ref(name).expect("push reference");
        reference_population += 1;
    }
    assert!(reference_population > 0, "fixture must have refs before counting commits");
    walk.try_fold(0usize, |count, oid| oid.map(|_| count + 1)).expect("reachable commit")
}

fn manifest(repository: &Repository) -> Value {
    let content = fs::read(repository.path().join(MANIFEST_FILE)).expect("fixture manifest");
    serde_json::from_slice(&content).expect("manifest JSON")
}

#[test]
fn small_fixture_is_reproducible_and_has_eight_commits_and_six_hundred_files() {
    let root = TempDir::new().expect("fixture root");
    let first_path = root.path().join("first");
    let second_path = root.path().join("second");
    let first = fixture("small", None, &first_path);
    let second = fixture("small", None, &second_path);
    assert_eq!(first, second, "fixture contents and commit IDs must be deterministic");
    let repository = Repository::open(&first_path).expect("small repository");
    assert_eq!(first, manifest(&repository));
    let commit_population = reachable_commits(&repository);
    assert_eq!(commit_population, SMALL_COMMITS);
    let head = repository.head().expect("head").peel_to_commit().expect("head commit");
    let tree = head.tree().expect("head tree");
    let file_population = tree.iter().count();
    assert_eq!(file_population, SMALL_FILES);
    assert_eq!(first["commits"].as_u64(), Some(SMALL_COMMITS as u64));
    assert_eq!(first["files"].as_u64(), Some(SMALL_FILES as u64));
    assert_eq!(first["branches"].as_u64(), Some(1));
    assert_eq!(repository.head().expect("head").name().expect("head name"), MAIN_REF);
    assert!(first_path.join("file-0599.txt").is_file());
    assert!(repository.statuses(None).expect("statuses").is_empty());
}

#[test]
fn medium_fixture_has_ten_thousand_reachable_commits_and_fifty_conflicting_branches() {
    let root = TempDir::new().expect("fixture root");
    let path = root.path().join("medium");
    let generated = fixture("medium", None, &path);
    let repository = Repository::open(&path).expect("medium repository");
    assert_eq!(generated, manifest(&repository));
    let branch_references: Vec<_> = repository
        .references_glob("refs/heads/*")
        .expect("branch references")
        .map(|reference| reference.expect("branch"))
        .collect();
    let branch_population = branch_references.len();
    assert!(branch_population > 1, "fixture must contain side branches");
    assert_eq!(branch_population, MEDIUM_BRANCHES);
    let commit_population = reachable_commits(&repository);
    assert_eq!(commit_population, MEDIUM_COMMITS);
    let main_oid = repository.refname_to_id(MAIN_REF).expect("main oid");
    let main = repository.find_commit(main_oid).expect("main commit");
    let mut side_population = 0usize;
    let mut conflict_population = 0usize;
    for reference in branch_references {
        let name = reference.name().expect("UTF-8 branch name");
        if name == MAIN_REF {
            continue;
        }
        side_population += 1;
        let side = reference.peel_to_commit().expect("side commit");
        let index = repository.merge_commits(&main, &side, None).expect("merge index");
        if index.has_conflicts() {
            conflict_population += 1;
        }
    }
    assert_eq!(side_population, branch_population - 1);
    assert_eq!(conflict_population, side_population);
    assert_eq!(generated["commits"].as_u64(), Some(MEDIUM_COMMITS as u64));
    assert_eq!(generated["branches"].as_u64(), Some(MEDIUM_BRANCHES as u64));
    assert_eq!(generated["conflictPairs"].as_u64(), Some(side_population as u64));
    assert!(repository.statuses(None).expect("statuses").is_empty());
}

#[test]
fn snapshot_survives_source_removal_and_large_rejects_an_undersized_source() {
    let root = TempDir::new().expect("fixture root");
    let source = root.path().join("source");
    let destination = root.path().join("snapshot");
    let rejected = root.path().join("too-small");
    let nested = source.join("nested.git");
    let small = fixture("small", None, &source);
    let source_repository = Repository::open(&source).expect("source repository");
    let source_population = reachable_commits(&source_repository);
    assert_eq!(source_population, SMALL_COMMITS);
    assert!(source_population < LARGE_MINIMUM_COMMITS);
    drop(source_repository);
    let output = Command::new(env!("CARGO_BIN_EXE_e2e_fixtures"))
        .arg("large")
        .arg(&source)
        .arg(&rejected)
        .output()
        .expect("run large fixture preflight");
    assert!(!output.status.success());
    assert!(!rejected.exists(), "rejected fixture must leave no directory");
    let nested_output = Command::new(env!("CARGO_BIN_EXE_e2e_fixtures"))
        .arg("snapshot")
        .arg(&source)
        .arg(&nested)
        .output()
        .expect("run nested snapshot preflight");
    assert!(!nested_output.status.success());
    assert!(!nested.exists(), "snapshot must leave the source worktree untouched");
    let snapshot = fixture("snapshot", Some(&source), &destination);
    assert_eq!(snapshot["commits"].as_u64(), Some(SMALL_COMMITS as u64));
    assert_eq!(snapshot["head"], small["head"]);
    fs::remove_dir_all(&source).expect("remove source repository");
    let repository = Repository::open_bare(&destination).expect("snapshot repository");
    let head: Oid = snapshot["head"].as_str().expect("snapshot head").parse().expect("head oid");
    assert_eq!(repository.head().expect("snapshot head").target(), Some(head));
    assert_eq!(reachable_commits(&repository), SMALL_COMMITS);
    assert_eq!(snapshot, manifest(&repository));
    assert!(snapshot["objectFiles"].as_u64().expect("object count") > 0);
}
