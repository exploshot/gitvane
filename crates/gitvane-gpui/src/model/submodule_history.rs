use shared_errors::Error;
use shared_types::CommitNode;

use super::graph::commit_matches;
use super::management::ManagementAction;
use super::repository::Listing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmoduleModalAction {
    Query(String),
    Select(usize),
    Manage(ManagementAction),
}

#[derive(Debug, Clone)]
pub struct SubmoduleHistory {
    listing: Listing<(Vec<CommitNode>, bool)>,
    query: String,
    selected: Option<String>,
}

impl Default for SubmoduleHistory {
    fn default() -> Self {
        Self { listing: Listing::Pending, query: String::new(), selected: None }
    }
}

impl SubmoduleHistory {
    pub fn set(&mut self, nodes: Vec<CommitNode>, more: bool) {
        self.listing = Listing::Listed((nodes, more));
    }

    pub fn fail(&mut self, error: Error) {
        self.listing = Listing::Unavailable(error);
    }

    pub fn listing(&self) -> &Listing<(Vec<CommitNode>, bool)> {
        &self.listing
    }

    pub fn nodes(&self) -> &[CommitNode] {
        self.listing.listed().map_or(&[], |(nodes, _)| nodes.as_slice())
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    pub fn select(&mut self, index: usize) -> bool {
        let sha = self.nodes().get(index).map(|node| node.sha.clone());
        let known = sha.is_some();
        if known {
            self.selected = sha;
        }
        known
    }

    pub fn selected(&self) -> Option<&str> {
        let sha = self.selected.as_deref()?;
        self.nodes().iter().any(|node| node.sha == sha).then_some(sha)
    }

    pub fn visible(&self) -> Vec<(usize, &CommitNode)> {
        let needle = self.query.trim().to_lowercase();
        self.nodes()
            .iter()
            .enumerate()
            .filter(|(_, node)| needle.is_empty() || commit_matches(node, &needle))
            .collect()
    }
}
