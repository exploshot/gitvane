use std::sync::Arc;

use shared_types::{CommitGraph, CommitNode};

pub fn valid_pinned_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn commit_graph(nodes: Arc<Vec<CommitNode>>, pinned_sha: Option<&str>) -> CommitGraph {
    let layout = git_engine::layout_commits(&nodes, pinned_sha);
    CommitGraph { nodes, layout }
}
