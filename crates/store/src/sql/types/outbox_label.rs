use serde::{Deserialize, Deserializer, Serializer, de, ser};
use shared_types::outbox::{OutboxConflictReason, OutboxState};

use crate::sql::error::bounded_value;

const INVALID_LABEL: &str = "stored outbox state label is not a known variant";
const UNLABELLED_STATE: &str = "outbox state has no stored label";

const LABELS: [(OutboxState, &str); 11] = [
    (OutboxState::Queued, "drafting"),
    (OutboxState::Sending, "submitting"),
    (OutboxState::Uncertain, "unconfirmed"),
    (OutboxState::Sent, "submitted"),
    (OutboxState::Conflict(OutboxConflictReason::Discarded), "discarded"),
    (OutboxState::Conflict(OutboxConflictReason::HeadMoved), "conflict_head_moved"),
    (OutboxState::Conflict(OutboxConflictReason::Rejected), "conflict_rejected"),
    (OutboxState::Conflict(OutboxConflictReason::Validation), "conflict_validation"),
    (OutboxState::Conflict(OutboxConflictReason::OutdatedAnchor), "conflict_outdated_anchor"),
    (OutboxState::Conflict(OutboxConflictReason::ForcePushed), "conflict_force_pushed"),
    (OutboxState::Conflict(OutboxConflictReason::Closed), "conflict_closed"),
];

pub fn serialize<S: Serializer>(
    state: &OutboxState,
    serializer: S,
) -> core::result::Result<S::Ok, S::Error> {
    let (_, label) = LABELS
        .iter()
        .find(|(candidate, _)| candidate == state)
        .ok_or_else(|| ser::Error::custom(UNLABELLED_STATE))?;
    serializer.serialize_str(label)
}

pub fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> core::result::Result<OutboxState, D::Error> {
    let raw = String::deserialize(deserializer)?;
    let (state, _) = LABELS
        .iter()
        .find(|(_, label)| *label == raw)
        .ok_or_else(|| de::Error::custom(format!("{INVALID_LABEL}: {}", bounded_value(&raw))))?;
    Ok(*state)
}
