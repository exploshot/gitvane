#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AgentLeaseStatus {
    Active,
    Expired,
    Broken,
    OwnerClosed,
    Draining,
}

/// A live, in-process agent worktree lease read for the desktop UI (NGG-243).
/// `remaining_ms` counts down from this response, never an absolute instant,
/// so the webview never has to reconcile its clock against the backend's.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentWorktreeLease {
    pub lease_id: String,
    pub worktree_path: String,
    pub owner: String,
    pub task_id: String,
    pub remaining_ms: u64,
    pub status: AgentLeaseStatus,
}
