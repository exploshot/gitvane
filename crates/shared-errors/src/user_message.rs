use crate::{Error, ErrorClass};

const LEASE_SETTLEMENT_MESSAGE: &str = "repository lease settlement failed";
const WORKTREE_REMOVE_DIRTY_MESSAGE: &str =
    "the worktree has uncommitted changes and was not removed";
const WORKTREE_REMOVE_LOCKED_MESSAGE: &str = "the worktree is locked and was not removed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageAudience {
    Local,
    Remote,
}

impl Error {
    pub fn user_message(&self, audience: MessageAudience) -> String {
        match self {
            Self::Dispatch { source, .. } => source.user_message(audience),
            Self::PrimaryCleanup { primary, .. } if audience == MessageAudience::Remote => {
                primary.user_message(audience)
            }
            Self::LeaseSettlement { .. } => LEASE_SETTLEMENT_MESSAGE.to_owned(),
            Self::WorktreeRemoveDirty { .. } => WORKTREE_REMOVE_DIRTY_MESSAGE.to_owned(),
            Self::WorktreeRemoveDirtyCounts { modified, untracked, .. } => format!(
                "the worktree contains {modified} modified and {untracked} untracked paths and was not removed"
            ),
            Self::WorktreeRemoveLocked { .. } => WORKTREE_REMOVE_LOCKED_MESSAGE.to_owned(),
            Self::MicroVmTeardown { session_id, residue } => {
                let residue_count = residue.len();
                format!(
                    "microVM teardown failed for session {session_id}: {residue_count} residual resources remain"
                )
            }
            Self::MicroVmRefused { .. }
            | Self::PeerDatabaseNewer { .. }
            | Self::DaemonDatabaseNewer { .. } => self.to_string(),
            _ => match (audience, self.class()) {
                (MessageAudience::Local, _)
                | (MessageAudience::Remote, ErrorClass::InvalidInput) => self.to_string(),
                (MessageAudience::Remote, class) => {
                    format!("{} error ({})", class.as_str(), self.code())
                }
            },
        }
    }
}
