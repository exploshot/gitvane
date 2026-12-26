use shared_errors::{Error, TerminalError};
use shared_types::agent_runtime::{IsolationClass, RunState};
use workspace_runtime::agent_runs::vm_terminal_availability;

const STATES: [RunState; 12] = [
    RunState::Queued,
    RunState::WaitingForAccount,
    RunState::Preparing,
    RunState::Running,
    RunState::Idle,
    RunState::Pausing,
    RunState::Paused,
    RunState::Cancelling,
    RunState::Completed,
    RunState::Failed,
    RunState::Cancelled,
    RunState::RecoveryBlocked,
];
const ENDED_STATES: usize = 4;
const NOT_READY_STATES: usize = 7;

fn refusal(state: RunState, isolation: Option<IsolationClass>) -> Option<TerminalError> {
    match vm_terminal_availability(state, isolation) {
        Ok(()) => None,
        Err(Error::Terminal { reason }) => Some(reason),
        Err(other) => panic!("unexpected error {other}"),
    }
}

#[test]
fn only_a_running_microvm_run_offers_a_terminal() {
    let refusals: Vec<_> =
        STATES.iter().map(|state| refusal(*state, Some(IsolationClass::MicroVm))).collect();
    let count = |expected| refusals.iter().filter(|found| **found == expected).count();
    assert_eq!(count(None), 1);
    assert_eq!(refusal(RunState::Running, Some(IsolationClass::MicroVm)), None);
    assert_eq!(count(Some(TerminalError::RunEnded)), ENDED_STATES);
    assert_eq!(count(Some(TerminalError::RunNotReady)), NOT_READY_STATES);
    assert_eq!(
        refusal(RunState::Preparing, Some(IsolationClass::MicroVm)),
        Some(TerminalError::RunNotReady)
    );
}

#[test]
fn a_run_on_this_computer_has_no_terminal_in_a_virtual_machine() {
    for isolation in [None, Some(IsolationClass::Host)] {
        assert_eq!(refusal(RunState::Running, isolation), Some(TerminalError::NoMicroVm));
    }
}
