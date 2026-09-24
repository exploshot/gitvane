use shared_types::{CommitGraph, CommitNode};

pub fn commit_graph(nodes: Vec<CommitNode>, pinned_sha: Option<&str>) -> CommitGraph {
    let layout = git_engine::layout_commits(&nodes, pinned_sha);
    CommitGraph { nodes, layout }
}
