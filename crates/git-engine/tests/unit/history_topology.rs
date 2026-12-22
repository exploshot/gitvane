use std::process::Command;

use super::*;

#[test]
fn damaged_commit_graph_files_are_left_out() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    assert!(CommitGraphFile::open(&repo).unwrap().is_none());
    let info = repo.path().join(INFO_DIRECTORY);
    std::fs::create_dir_all(&info).unwrap();
    let beyond_the_file = [SIGNATURE, &[3, 0], &[0xff; 3 * CHUNK_ENTRY_BYTES]].concat();
    for damaged in [b"fixture presence".to_vec(), SIGNATURE.to_vec(), beyond_the_file] {
        std::fs::write(info.join(GRAPH_FILE), damaged).unwrap();
        assert!(CommitGraphFile::open(&repo).unwrap().is_none());
    }
    std::fs::remove_file(info.join(GRAPH_FILE)).unwrap();
    std::fs::create_dir(info.join(CHAIN_DIRECTORY)).unwrap();
    std::fs::write(info.join(CHAIN_DIRECTORY).join(CHAIN_FILE), "../commit-graph\n").unwrap();
    assert!(CommitGraphFile::open(&repo).unwrap().is_none());
}

#[test]
fn log_walk_follows_replace_refs_like_stock_git() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature =
        git2::Signature::new("Fixture", "fixture@example.test", &git2::Time::new(1000, 0)).unwrap();
    let root =
        repo.commit(Some("refs/heads/main"), &signature, &signature, "root", &tree, &[]).unwrap();
    let left = repo
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "left",
            &tree,
            &[&repo.find_commit(root).unwrap()],
        )
        .unwrap();
    let right = repo
        .commit(
            Some("refs/heads/side"),
            &signature,
            &signature,
            "right",
            &tree,
            &[&repo.find_commit(root).unwrap()],
        )
        .unwrap();
    let merge = repo
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "merge",
            &tree,
            &[&repo.find_commit(left).unwrap(), &repo.find_commit(right).unwrap()],
        )
        .unwrap();
    let replacement = repo
        .commit(
            None,
            &signature,
            &signature,
            "grafted merge",
            &tree,
            &[&repo.find_commit(left).unwrap()],
        )
        .unwrap();
    repo.reference(&format!("refs/replace/{merge}"), replacement, false, "fixture").unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let positive = vec![merge.to_string()];
    let walked_parents = |repo: &Repository| {
        let records = crate::log_walk::walk_log(
            repo,
            &crate::log_walk::LogRange {
                positive: &positive,
                hidden: &[],
                filter: &crate::graph_pages::LogFilter::default(),
                order: crate::log_walk::LogOrder::Topological,
                skip: 0,
                count: None,
            },
            &mut || Ok(()),
        )
        .unwrap();
        records
            .into_iter()
            .find(|(oid, _, _)| *oid == merge)
            .map(|(_, _, parents)| parents)
            .unwrap()
    };
    let git_parents = |directory: &std::path::Path, merge: Oid| {
        let output = Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(["log", "--no-walk", "--format=%P", &merge.to_string()])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .split_whitespace()
            .map(|hex| Oid::from_str(hex).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(walked_parents(&repo), vec![left]);
    assert_eq!(git_parents(directory.path(), merge), vec![left]);
    let mut config = repo.config().unwrap();
    config.set_bool("core.useReplaceRefs", false).unwrap();
    assert_eq!(walked_parents(&repo), vec![left, right]);
    assert_eq!(git_parents(directory.path(), merge), vec![left, right]);
}

#[test]
fn accelerated_odb_snapshot_matches_raw_order_and_ignores_replace_refs() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature =
        git2::Signature::new("Fixture", "fixture@example.test", &git2::Time::new(123, 0)).unwrap();
    let root =
        repo.commit(Some("refs/heads/main"), &signature, &signature, "root", &tree, &[]).unwrap();
    let parent = repo.find_commit(root).unwrap();
    let left = repo
        .commit(Some("refs/heads/main"), &signature, &signature, "left", &tree, &[&parent])
        .unwrap();
    let right = repo
        .commit(Some("refs/heads/side"), &signature, &signature, "right", &tree, &[&parent])
        .unwrap();
    let merge = repo
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "merge",
            &tree,
            &[&repo.find_commit(left).unwrap(), &repo.find_commit(right).unwrap()],
        )
        .unwrap();
    let replacement = repo.commit(None, &signature, &signature, "replacement", &tree, &[]).unwrap();
    let replace_ref = format!("refs/replace/{merge}");
    repo.reference(&replace_ref, replacement, false, "fixture").unwrap();
    repo.set_head("refs/heads/main").unwrap();
    assert!(CommitGraphFile::open(&repo).unwrap().is_none());
    let snapshot =
        crate::capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let collect = || {
        let mut result = Vec::new();
        crate::stream_commit_history(
            &snapshot,
            1,
            || Ok(()),
            |_, batch| {
                result.extend_from_slice(batch);
                Ok(())
            },
        )
        .unwrap();
        result
    };
    let expected = collect();
    assert_eq!(expected.len(), 4);
    repo.find_reference(&replace_ref).unwrap().delete().unwrap();
    let write = |arguments: &[&str]| {
        let status = Command::new("git")
            .arg("--no-replace-objects")
            .arg("-C")
            .arg(directory.path())
            .args(["commit-graph", "write", "--reachable"])
            .args(arguments)
            .status()
            .unwrap();
        assert!(status.success());
    };
    write(&[]);
    let graph = CommitGraphFile::open(&repo).unwrap().unwrap();
    let topology = read(&repo, &graph, &[merge, right], &mut || Ok(())).unwrap();
    assert_eq!(topology.len(), 4);
    assert_eq!(topology[&merge].parents, vec![left, right]);
    assert_eq!((topology[&merge].generation, topology[&root].generation), (3, 1));
    assert_eq!(topology[&merge].timestamp, 123);
    assert_eq!(serde_json::to_value(collect()).unwrap(), serde_json::to_value(&expected).unwrap());
    repo.reference(&replace_ref, replacement, false, "fixture").unwrap();
    assert!(CommitGraphFile::open(&repo).unwrap().is_none());
    assert_eq!(serde_json::to_value(collect()).unwrap(), serde_json::to_value(&expected).unwrap());
    repo.find_reference(&replace_ref).unwrap().delete().unwrap();
    std::fs::write(repo.path().join("shallow"), format!("{merge}\n")).unwrap();
    assert!(CommitGraphFile::open(&repo).unwrap().is_none());
    assert_eq!(serde_json::to_value(collect()).unwrap(), serde_json::to_value(&expected).unwrap());
    std::fs::remove_file(repo.path().join("shallow")).unwrap();
    std::fs::remove_file(repo.path().join("objects/info/commit-graph")).unwrap();
    write(&["--split=no-merge"]);
    let commits = [merge, left, right].map(|oid| repo.find_commit(oid).unwrap());
    let octopus = repo
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "octopus",
            &tree,
            &commits.each_ref(),
        )
        .unwrap();
    write(&["--split=no-merge"]);
    let chain = CommitGraphFile::open(&repo).unwrap().unwrap();
    assert_eq!(chain.layers.len(), 2);
    let layered = chain.commit(octopus).unwrap();
    assert_eq!((layered.parents, layered.generation), (vec![merge, left, right], 4));
    std::fs::write(repo.path().join("info/grafts"), format!("{merge}\n")).unwrap();
    assert!(CommitGraphFile::open(&repo).unwrap().is_none());
}
