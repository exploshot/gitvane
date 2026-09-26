use crate::RebaseRecovery;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RebaseRecoveryUnavailableReason {
    AbandonedIncomplete,
    RegistrationInvalid,
    SessionUnreadable,
    SessionForeign,
    SessionNotPaused,
    SequencerDamaged,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RebaseRecoveryUnavailable {
    pub registration_path: String,
    pub sequencer_path: String,
    pub reason: RebaseRecoveryUnavailableReason,
    pub detail: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "kind", content = "value")]
pub enum RebaseRecoveryEntry {
    Available(RebaseRecovery),
    Unavailable(RebaseRecoveryUnavailable),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RebaseRecoveryListing {
    pub entries: Vec<RebaseRecoveryEntry>,
}
