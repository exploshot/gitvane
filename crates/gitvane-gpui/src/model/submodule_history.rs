use shared_types::CommitNode;

use super::management::ManagementAction;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmoduleModalAction {
    Query(String),
    Select(usize),
    Manage(ManagementAction),
}

#[derive(Debug, Clone, Default)]
enum Phase {
    #[default]
    Idle,
    Loading,
    Ready {
        nodes: Vec<CommitNode>,
        more: bool,
    },
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleHistoryState {
    Idle,
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Default)]
pub struct SubmoduleHistory {
    phase: Phase,
    query: String,
    selected: Option<usize>,
}

impl SubmoduleHistory {
    pub fn begin(&mut self) {
        self.phase = Phase::Loading;
        self.selected = None;
    }

    pub fn set(&mut self, nodes: Vec<CommitNode>, more: bool) {
        self.phase = Phase::Ready { nodes, more };
    }

    pub fn fail(&mut self) {
        self.phase = Phase::Failed;
    }

    pub fn state(&self) -> SubmoduleHistoryState {
        match self.phase {
            Phase::Idle => SubmoduleHistoryState::Idle,
            Phase::Loading => SubmoduleHistoryState::Loading,
            Phase::Ready { .. } => SubmoduleHistoryState::Ready,
            Phase::Failed => SubmoduleHistoryState::Failed,
        }
    }

    pub fn nodes(&self) -> &[CommitNode] {
        match &self.phase {
            Phase::Ready { nodes, .. } => nodes,
            Phase::Idle | Phase::Loading | Phase::Failed => &[],
        }
    }

    pub fn truncated(&self) -> bool {
        matches!(self.phase, Phase::Ready { more: true, .. })
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    pub fn select(&mut self, index: usize) -> bool {
        let known = index < self.nodes().len();
        if known {
            self.selected = Some(index);
        }
        known
    }

    pub fn selected(&self) -> Option<&CommitNode> {
        self.nodes().get(self.selected?)
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    pub fn visible(&self) -> Vec<(usize, &CommitNode)> {
        let needle = self.query.trim().to_lowercase();
        self.nodes()
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                needle.is_empty()
                    || [node.summary.as_str(), node.author.name.as_str(), node.sha.as_str()]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&needle))
            })
            .collect()
    }
}
