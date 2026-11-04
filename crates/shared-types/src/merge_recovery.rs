use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeRecoveryToken {
    pub worktree_path: String,
    pub head_ref: Option<String>,
    pub head_oid: String,
    pub merge_head_oid: String,
    pub orig_head_oid: String,
    pub merge_head_fingerprint: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MergeRecoveryState {
    Idle,
    Conflicted {
        session: MergeRecoveryToken,
        #[serde(rename = "pendingConflicts")]
        pending_conflicts: Vec<String>,
    },
    Ready {
        session: MergeRecoveryToken,
    },
}

impl MergeRecoveryState {
    pub fn session(&self) -> Option<&MergeRecoveryToken> {
        match self {
            Self::Idle => None,
            Self::Conflicted { session, .. } | Self::Ready { session } => Some(session),
        }
    }
}
