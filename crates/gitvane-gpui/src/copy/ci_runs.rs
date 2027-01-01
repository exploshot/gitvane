use shared_types::ci_runs::CiRunState;

pub fn ci_state_label(state: CiRunState) -> &'static str {
    match state {
        CiRunState::Queued => super::COMMON_QUEUED.as_str(),
        CiRunState::Running => super::COMMON_RUNNING.as_str(),
        CiRunState::Success => super::CI_STATE_SUCCESS.as_str(),
        CiRunState::Failure => super::CI_STATE_FAILURE.as_str(),
        CiRunState::Cancelled => super::COMMON_CANCELLED.as_str(),
        CiRunState::Skipped => super::COMMON_SKIPPED.as_str(),
        CiRunState::Waiting => super::COMMON_WAITING.as_str(),
        CiRunState::Unknown => super::COMMON_UNKNOWN.as_str(),
    }
}
