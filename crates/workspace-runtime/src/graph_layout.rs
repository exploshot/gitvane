use std::sync::Arc;

use shared_errors::Error;
use shared_types::{CommitGraph, CommitNode};

const INVALID_PINNED_SHA: &str = "pinned commit is not an object id";

pub fn valid_pinned_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn validate_pinned_sha(pinned_sha: Option<&str>) -> Result<(), Error> {
    if pinned_sha.is_some_and(|sha| !valid_pinned_sha(sha)) {
        return Err(Error::Validation { reason: INVALID_PINNED_SHA.to_owned() });
    }
    Ok(())
}

pub fn commit_graph(nodes: Arc<Vec<CommitNode>>, pinned_sha: Option<&str>) -> CommitGraph {
    let layout = engine_shared::layout_commits(&nodes, pinned_sha);
    CommitGraph { nodes, layout }
}
