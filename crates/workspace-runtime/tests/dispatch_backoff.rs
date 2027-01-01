use std::collections::{HashMap, HashSet};
use std::time::Duration;

use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::AgentRunId;
use tokio::time::Instant;
use workspace_runtime::dispatch_backoff::{
    DISPATCH_BACKOFF_INITIAL, DISPATCH_BACKOFF_MAX, DispatchBackoff,
};

const RUN_ID_BYTES: usize = 16;
const BLOCKED_RUN: u8 = 1;
const HOLDER_RUN: u8 = 2;
const DOUBLINGS_TO_CAP: u64 = 8;
const ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";

fn run(id: u8) -> AgentRunId {
    AgentRunId::from_bytes([id; RUN_ID_BYTES])
}

#[test]
fn delay_doubles_from_the_initial_delay_up_to_the_maximum() {
    let origin = Instant::now();
    let mut backoff = DispatchBackoff::default();
    let blocked = run(BLOCKED_RUN);
    let mut delays = Vec::new();
    let mut now = origin;
    for _ in 0..=DOUBLINGS_TO_CAP + 1 {
        backoff.record_conflict(blocked, now);
        let mut waited = Duration::ZERO;
        while backoff.is_waiting(blocked, now + waited) {
            waited += Duration::from_millis(1);
        }
        delays.push(waited);
        now += waited;
    }
    assert!(!delays.is_empty());
    assert_eq!(delays[0], DISPATCH_BACKOFF_INITIAL);
    assert!(delays.windows(2).all(|pair| pair[1] >= pair[0]));
    assert_eq!(delays.last().copied(), Some(DISPATCH_BACKOFF_MAX));
    assert!(delays.iter().all(|delay| *delay <= DISPATCH_BACKOFF_MAX));
}

#[test]
fn only_a_freed_account_or_a_new_sign_in_retries_a_waiting_run_at_once() {
    let now = Instant::now();
    let mut backoff = DispatchBackoff::default();
    let waiting = run(BLOCKED_RUN);
    let holder = HashSet::from([run(HOLDER_RUN)]);
    let account = AccountId::try_from(ACCOUNT.to_owned()).expect("account ID");
    let one = HashMap::from([(account.clone(), 1)]);
    let two = HashMap::from([(account, 2)]);
    backoff.observe_sign_ins(holder.clone(), one.clone());
    backoff.set_sign_in_wait(waiting, true);
    backoff.record_conflict(waiting, now);

    backoff.observe_sign_ins(holder.clone(), one.clone());
    assert!(backoff.is_waiting(waiting, now));

    backoff.observe_sign_ins(HashSet::new(), one);
    assert!(!backoff.is_waiting(waiting, now));

    backoff.record_conflict(waiting, now);
    backoff.observe_sign_ins(HashSet::new(), two);
    assert!(!backoff.is_waiting(waiting, now));
}
