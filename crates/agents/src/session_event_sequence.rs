use shared_types::microvm::SessionEvent;

pub(crate) const UNASSIGNED_SESSION_EVENT_SEQUENCE: u64 = 0;

pub(crate) fn is_valid_next_session_event(
    previous_sequence: Option<u64>,
    event: &SessionEvent,
) -> bool {
    let sequence = event.sequence();
    sequence != UNASSIGNED_SESSION_EVENT_SEQUENCE
        && previous_sequence.is_none_or(|previous| sequence > previous)
}
