#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PullRequestFactPresence {
    pub assignees: bool,
    pub ci_status: bool,
    pub has_conflict: bool,
    pub is_stacked: bool,
    pub additions: bool,
    pub deletions: bool,
    pub changes_count: bool,
    pub head_ref_name: bool,
    pub base_ref_name: bool,
}

impl PullRequestFactPresence {
    pub fn any(self) -> bool {
        self.assignees
            || self.ci_status
            || self.has_conflict
            || self.is_stacked
            || self.additions
            || self.deletions
            || self.changes_count
            || self.head_ref_name
            || self.base_ref_name
    }
}
