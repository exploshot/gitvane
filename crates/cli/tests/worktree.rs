mod common;

use common::{assert_success, gv_in, json_in};
use std::{collections::BTreeMap, path::Path, time::SystemTime};

fn file_states(root: &Path) -> BTreeMap<std::path::PathBuf, (Vec<u8>, SystemTime)> {
    let mut states = BTreeMap::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            states.extend(file_states(&path));
        } else {
            let metadata = path.metadata().unwrap();
            states
                .insert(path.clone(), (std::fs::read(path).unwrap(), metadata.modified().unwrap()));
        }
    }
    states
}

#[test]
fn standalone_binary_lists_real_linked_worktree_without_changing_repository() {
    let temp = tempfile::tempdir().unwrap();
    let main_path = temp.path().join("main repository");
    let repo = git2::Repository::init(&main_path).unwrap();
    let tree_oid = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("CLI fixture", "cli@example.invalid").unwrap();
    let oid = repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let commit = repo.find_commit(oid).unwrap();
    let branch = repo.branch("linked", &commit, false).unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked_path = temp.path().join("linked repository");
    repo.worktree("linked", &linked_path, Some(&options)).unwrap();
    let expected_population = repo.worktrees().unwrap().len() + 1;
    assert!(expected_population > 1);
    let before = file_states(temp.path());
    assert!(!before.is_empty());
    let output = gv_in(&main_path, ["worktree", "list", "--json"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_success(&reply, "worktree.list", "worktrees");
    let worktrees = reply["result"]["data"].as_array().unwrap();
    assert_eq!(worktrees.len(), expected_population);
    for path in [&main_path, &linked_path] {
        let canonical = path.canonicalize().unwrap();
        let item =
            worktrees.iter().find(|item| item["path"] == canonical.to_str().unwrap()).unwrap();
        assert_eq!(item["headOid"], oid.to_string());
    }
    assert_eq!(file_states(temp.path()), before);
    assert_eq!(repo.head().unwrap().target(), Some(oid));
}

#[test]
fn human_table_and_json_describe_the_same_repository() {
    let fixture = common::repository();
    let human = gv_in(&fixture.path, ["worktree", "list"]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(human.stderr.is_empty());
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.starts_with("Worktrees\nBRANCH"));
    let (exit, reply) = json_in(&fixture.path, ["worktree", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.list", "worktrees");
    let rows = reply["result"]["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    for row in rows {
        assert!(human.contains(row["path"].as_str().unwrap()));
    }
    assert_eq!(human.lines().count(), rows.len() + 2);
}
