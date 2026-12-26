use crate::{Error, ErrorClass, PEER_DATABASE_NEWER_CODE};

const LEASE_SETTLEMENT_MESSAGE: &str = "repository lease settlement failed";
const WORKTREE_REMOVE_DIRTY_MESSAGE: &str =
    "the worktree has uncommitted changes and was not removed";
const WORKTREE_REMOVE_LOCKED_MESSAGE: &str = "the worktree is locked and was not removed";
const SETTINGS_FILE_INVALID_MESSAGE: &str = "settings file is invalid";
const VALIDATION_REDACTED_MESSAGE: &str = "validation rejected input, details withheld";
const WIRE_REASON_PUNCTUATION: &str = " -_,.:;\"";
const WIRE_REASON_MAX_BYTES: usize = 200;

fn is_wire_safe_reason(reason: &str) -> bool {
    !reason.is_empty()
        && reason.len() <= WIRE_REASON_MAX_BYTES
        && reason.chars().all(|c| c.is_ascii_alphanumeric() || WIRE_REASON_PUNCTUATION.contains(c))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageAudience {
    Local,
    Remote,
}

impl Error {
    pub fn validation_reason(&self) -> Option<&str> {
        match self {
            Self::Validation { reason }
            | Self::ReviewHeadChanged { reason }
            | Self::ProviderResponseOversized { reason } => Some(reason),
            Self::ProviderAccountNotConnected => Some(crate::ACCOUNT_NOT_CONNECTED_REASON),
            Self::OAuthCallbackUnmatched => Some(crate::CALLBACK_UNMATCHED_REASON),
            Self::ProviderPageRepeated => Some(crate::PAGE_REPEATED_REASON),
            Self::DiffRangeMalformed => Some(crate::DIFF_RANGE_REASON),
            Self::RevisionInvalid { .. } => Some(crate::REVISION_INVALID_REASON),
            Self::StackCandidateStale => Some(crate::STACK_CANDIDATE_REASON),
            _ => None,
        }
    }

    pub fn user_message(&self, audience: MessageAudience) -> String {
        match self {
            Self::Dispatch { source, .. } => source.user_message(audience),
            Self::PrimaryCleanup { primary, .. } if audience == MessageAudience::Remote => {
                primary.user_message(audience)
            }
            Self::DiscardInterrupted { primary, id } => {
                let primary = primary.user_message(audience);
                format!("{primary}{}", crate::render_saved_discard(id))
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
            | Self::SubtreeUpstreamShared { .. }
            | Self::PeerDatabaseNewer { .. }
            | Self::DaemonDatabaseNewer { .. }
            | Self::StoreHeldByOtherVersion { .. } => self.to_string(),
            Self::RemoteCall { code, .. } if *code == PEER_DATABASE_NEWER_CODE => self.to_string(),
            Self::SettingsFile { line: Some(line), .. } if audience == MessageAudience::Remote => {
                format!("{SETTINGS_FILE_INVALID_MESSAGE} ({}) at line {line}", self.code())
            }
            Self::SettingsFile { line: None, .. } if audience == MessageAudience::Remote => {
                format!("{SETTINGS_FILE_INVALID_MESSAGE} ({})", self.code())
            }
            error
                if audience == MessageAudience::Remote
                    && error
                        .validation_reason()
                        .is_some_and(|reason| !is_wire_safe_reason(reason)) =>
            {
                format!("{VALIDATION_REDACTED_MESSAGE} ({})", self.code())
            }
            Self::BranchMutationRefused { detail, .. }
                if audience == MessageAudience::Remote && is_wire_safe_reason(detail) =>
            {
                format!("{} error ({}): {detail}", self.class().as_str(), self.code())
            }
            Self::RepositoryMetadataChanged { role, .. } if audience == MessageAudience::Remote => {
                format!("{} error ({}): {role}", self.class().as_str(), self.code())
            }
            Self::TagTargetInvalid { tag_name, target_oid, .. }
                if audience == MessageAudience::Remote =>
            {
                format!("tag '{tag_name}' target {target_oid} is invalid ({})", self.code())
            }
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
