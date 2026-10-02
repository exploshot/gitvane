use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::get_commit_graph;
use git2::{Oid, Repository};

const FILE: &str = "history.txt";
const MAX_COMMIT_GRAPH_NODES: usize = 5_000;
const ORDERED_COMMIT_COUNT: usize = 12;
const CAP_OVERSHOOT: usize = 8;

struct Fixture {
    directory: std::path::PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

impl Fixture {
    fn new(name: &str, commits: usize) -> (Self, Vec<Oid>) {
        let directory = scratch_repo_path(name);
        std::fs::create_dir_all(&directory).unwrap();
        let repo = Repository::init(&directory).unwrap();
        let mut oids = Vec::with_capacity(commits);
        let mut parent = None;
        for index in 0..commits {
            write_file(&directory, FILE, &format!("commit {index}\n"));
            let mut git_index = repo.index().unwrap();
            git_index.add_path(std::path::Path::new(FILE)).unwrap();
            git_index.write().unwrap();
            let oid = commit_all(&repo, &format!("commit {index}"), parent);
            parent = Some(oid);
            oids.push(oid);
        }
        drop(repo);
        (Self { directory }, oids)
    }

    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }
}

#[test]
fn the_commit_graph_walk_yields_newest_first_along_a_linear_history() {
    let (fixture, oids) = Fixture::new("graph-order", ORDERED_COMMIT_COUNT);
    assert_eq!(oids.len(), ORDERED_COMMIT_COUNT);

    let nodes = get_commit_graph(fixture.path()).unwrap();

    assert_eq!(nodes.len(), ORDERED_COMMIT_COUNT);
    let observed: Vec<String> = nodes.iter().map(|node| node.sha.clone()).collect();
    let expected: Vec<String> = oids.iter().rev().map(Oid::to_string).collect();
    assert_eq!(observed, expected);
    for window in nodes.windows(2) {
        assert!(window[0].author.timestamp >= window[1].author.timestamp);
        assert_eq!(window[0].parents, vec![window[1].sha.clone()]);
    }
    assert!(nodes[ORDERED_COMMIT_COUNT - 1].parents.is_empty());
}

#[test]
fn the_commit_graph_window_stops_at_the_node_cap() {
    let population = MAX_COMMIT_GRAPH_NODES + CAP_OVERSHOOT;
    let (fixture, oids) = Fixture::new("graph-cap", population);
    assert!(oids.len() > MAX_COMMIT_GRAPH_NODES);

    let nodes = get_commit_graph(fixture.path()).unwrap();

    assert_eq!(nodes.len(), MAX_COMMIT_GRAPH_NODES);
    let newest = oids.last().unwrap().to_string();
    assert_eq!(nodes[0].sha, newest);
    let oldest_retained = oids[oids.len() - MAX_COMMIT_GRAPH_NODES].to_string();
    assert_eq!(nodes[MAX_COMMIT_GRAPH_NODES - 1].sha, oldest_retained);
    let unique: std::collections::HashSet<&str> =
        nodes.iter().map(|node| node.sha.as_str()).collect();
    assert_eq!(unique.len(), MAX_COMMIT_GRAPH_NODES);
}
