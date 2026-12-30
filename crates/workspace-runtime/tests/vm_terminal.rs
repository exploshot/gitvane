use shared_errors::{Error, TerminalError};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunState};
use workspace_runtime::agent_runs::vm_terminal_availability;
use workspace_runtime::vm_sign_ins::sign_in_demand;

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
const ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";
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

#[test]
fn a_sign_in_is_busy_only_while_another_run_really_works_with_it() {
    let account = AccountId::try_from(ACCOUNT.to_owned()).expect("account");
    let queued = AgentRunId::generate().expect("run");
    let other = AgentRunId::generate().expect("run");
    let demand = |holder: AgentRunId, state: RunState| {
        sign_in_demand(&[queued], &[(account.clone(), holder, state)])
    };

    let own = demand(queued, RunState::Queued);
    assert!(own.waiting.is_empty());

    let ended = demand(other, RunState::Completed);
    assert_eq!(ended.waiting, [queued]);
    assert!(ended.held.is_empty());

    let busy = demand(other, RunState::Running);
    assert_eq!(busy.waiting, [queued]);
    assert_eq!(busy.held.get(&account), Some(&1));
}
