use shared_types::ci_runs::CiRunState;

pub fn ci_state_label(state: CiRunState) -> &'static str {
    match state {
        CiRunState::Queued => super::CI_STATE_QUEUED.as_str(),
        CiRunState::Running => super::CI_STATE_RUNNING.as_str(),
        CiRunState::Success => super::CI_STATE_SUCCESS.as_str(),
        CiRunState::Failure => super::CI_STATE_FAILURE.as_str(),
        CiRunState::Cancelled => super::CI_STATE_CANCELLED.as_str(),
        CiRunState::Skipped => super::CI_STATE_SKIPPED.as_str(),
        CiRunState::Waiting => super::CI_STATE_WAITING.as_str(),
        CiRunState::Unknown => super::CI_STATE_UNKNOWN.as_str(),
    }
}
