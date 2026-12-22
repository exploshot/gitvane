use std::collections::HashMap;

use shared_errors::Error;
use shared_types::durable::MAX_GRAPH_PAGE_SIZE;
use shared_types::{BranchRef, CommitNode};

use super::graph::commit_matches;
use super::management::ManagementAction;
use super::repository::Listing;

const FIRST_PAGE_LIMIT: u32 = 50;
const PAGE_GROWTH_FACTOR: u32 = 2;
const REF_SEPARATOR: &str = ", ";

#[derive(Debug, Clone)]
pub struct SubmodulePage {
    pub nodes: Vec<CommitNode>,
    pub more: bool,
    pub refs: Listing<Vec<BranchRef>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmoduleModalAction {
    Query(String),
    Select(usize),
    LoadMore,
    Manage(ManagementAction),
}

#[derive(Debug, Clone)]
pub struct SubmoduleHistory {
    listing: Listing<(Vec<CommitNode>, bool)>,
    refs: HashMap<String, String>,
    query: String,
    selected: Option<String>,
    limit: u32,
    growing: bool,
}

impl Default for SubmoduleHistory {
    fn default() -> Self {
        Self {
            listing: Listing::Pending,
            refs: HashMap::new(),
            query: String::new(),
            selected: None,
            limit: FIRST_PAGE_LIMIT,
            growing: false,
        }
    }
}

impl SubmoduleHistory {
    pub fn set(&mut self, page: SubmodulePage) {
        self.growing = false;
        self.listing = Listing::Listed((page.nodes, page.more));
        self.refs.clear();
        for branch in page.refs.listed().into_iter().flatten() {
            let names = self.refs.entry(branch.target_sha.clone()).or_default();
            if !names.is_empty() {
                names.push_str(REF_SEPARATOR);
            }
            names.push_str(&branch.name);
        }
    }

    pub fn refs_at(&self, sha: &str) -> Option<&str> {
        self.refs.get(sha).map(String::as_str)
    }

    pub fn fail(&mut self, error: Error) {
        self.growing = false;
        if self.listing.listed().is_none() {
            self.listing = Listing::Unavailable(error);
        }
    }

    pub fn limit(&self) -> u32 {
        self.limit
    }

    pub fn can_grow(&self) -> bool {
        !self.growing
            && self.limit < MAX_GRAPH_PAGE_SIZE
            && self.listing.listed().is_some_and(|(_, more)| *more)
    }

    pub fn grow(&mut self) -> bool {
        let grows = self.can_grow();
        if grows {
            self.growing = true;
            self.limit = self.limit.saturating_mul(PAGE_GROWTH_FACTOR).min(MAX_GRAPH_PAGE_SIZE);
        }
        grows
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
