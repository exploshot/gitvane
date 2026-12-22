use std::time::Duration;

use providers::transport::backoff::{
    BackoffPolicy, BackoffState, MAX_CALL_DEADLINE, MAX_RETRY_ATTEMPTS, MAX_SINGLE_WAIT,
    MAX_TOTAL_BACKOFF, RetryContext, RetryDecision, RetryStop, safe_to_repeat,
};
use providers::transport::diagnostics::{ConnectionFailure, WriteDelivery};
use providers::transport::jitter::Jitter;
use providers::transport::rate_limit::{MAX_RETRY_AFTER_SECONDS, RetryAdvice};
use reqwest::Method;
use shared_errors::Result;

const ALL_FAILURES: [ConnectionFailure; 18] = [
    ConnectionFailure::Dns,
    ConnectionFailure::Timeout,
    ConnectionFailure::Trust,
    ConnectionFailure::Proxy,
    ConnectionFailure::ProxyAuthentication,
    ConnectionFailure::Routing,
    ConnectionFailure::Redirect,
    ConnectionFailure::Moved,
    ConnectionFailure::NotFound,
    ConnectionFailure::Authentication,
    ConnectionFailure::Authorization,
    ConnectionFailure::RateLimited,
    ConnectionFailure::UnsupportedVersion,
    ConnectionFailure::ServerUnavailable,
    ConnectionFailure::EmptyResponse,
    ConnectionFailure::MalformedResponse,
    ConnectionFailure::Protocol,
    ConnectionFailure::Unclassified,
];

const ALL_DELIVERIES: [WriteDelivery; 4] = [
    WriteDelivery::NeverSent,
    WriteDelivery::Unconfirmed,
    WriteDelivery::Answered,
    WriteDelivery::Rejected,
];

fn delivery_index(delivery: WriteDelivery) -> usize {
    match delivery {
        WriteDelivery::NeverSent => 0,
        WriteDelivery::Unconfirmed => 1,
        WriteDelivery::Answered => 2,
        WriteDelivery::Rejected => 3,
    }
}

fn contiguous(indices: &mut Vec<usize>) -> bool {
    indices.sort_unstable();
    indices.dedup();
    indices.iter().copied().eq(0..indices.len())
}

struct FixedJitter(u64);

impl Jitter for FixedJitter {
    fn millis_upto(&self, ceiling_millis: u64) -> Result<u64> {
        Ok(self.0.min(ceiling_millis))
    }
}

struct CeilingJitter;

impl Jitter for CeilingJitter {
    fn millis_upto(&self, ceiling_millis: u64) -> Result<u64> {
        Ok(ceiling_millis)
    }
}

fn method_table() -> Vec<(Method, bool)> {
    vec![
        (Method::GET, true),
        (Method::HEAD, true),
        (Method::OPTIONS, true),
        (Method::TRACE, true),
        (Method::PUT, true),
        (Method::DELETE, true),
        (Method::POST, false),
        (Method::PATCH, false),
        (Method::CONNECT, false),
    ]
}

fn assert_method_population(table: &[(Method, bool)]) {
    let mut names: Vec<&str> = table.iter().map(|(method, _)| method.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), table.len(), "the method table repeats a method");
    assert!(
        table.iter().any(|(_, idempotent)| *idempotent),
        "the method table has no idempotent method"
    );
    assert!(
        table.iter().any(|(_, idempotent)| !*idempotent),
        "the method table has no non-idempotent method"
    );
}

fn non_idempotent() -> Vec<Method> {
    method_table()
        .into_iter()
        .filter(|(_, idempotent)| !*idempotent)
        .map(|(method, _)| method)
        .collect()
}

fn context(method: &Method, failure: ConnectionFailure, advice: RetryAdvice) -> RetryContext<'_> {
    RetryContext {
        method,
        failure,
        delivery: WriteDelivery::NeverSent,
        advice,
        budget: MAX_CALL_DEADLINE,
    }
}

#[test]
fn a_write_is_only_repeated_when_it_provably_never_left_the_client() {
    let table = method_table();
    assert_method_population(&table);
    let expectations: Vec<(Method, WriteDelivery, bool)> = vec![
        (Method::GET, WriteDelivery::Unconfirmed, true),
        (Method::HEAD, WriteDelivery::Answered, true),
        (Method::PUT, WriteDelivery::Unconfirmed, true),
        (Method::DELETE, WriteDelivery::Unconfirmed, true),
        (Method::POST, WriteDelivery::NeverSent, true),
        (Method::PATCH, WriteDelivery::NeverSent, true),
        (Method::CONNECT, WriteDelivery::NeverSent, true),
        (Method::POST, WriteDelivery::Rejected, true),
        (Method::POST, WriteDelivery::Unconfirmed, false),
        (Method::POST, WriteDelivery::Answered, false),
        (Method::PATCH, WriteDelivery::Unconfirmed, false),
        (Method::CONNECT, WriteDelivery::Answered, false),
    ];
    let mut covered: Vec<usize> =
        expectations.iter().map(|(_, delivery, _)| delivery_index(*delivery)).collect();
    assert!(
        contiguous(&mut covered),
        "the repeat table does not cover every delivery class exactly once"
    );
    assert_eq!(covered.len(), ALL_DELIVERIES.len(), "the repeat table misses a delivery class");
    assert!(expectations.iter().any(|(_, _, safe)| *safe), "no repeatable case is exercised");
    assert!(expectations.iter().any(|(_, _, safe)| !*safe), "no refused case is exercised");
    let wrong: Vec<&Method> = expectations
        .iter()
        .filter(|(method, delivery, safe)| safe_to_repeat(method, *delivery) != *safe)
        .map(|(method, _, _)| method)
        .collect();
    assert!(wrong.is_empty(), "misclassified repeat decisions: {wrong:?}");
}

#[test]
fn a_delivered_write_is_never_retried_whatever_the_failure() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let methods = non_idempotent();
    assert!(!methods.is_empty(), "the non-idempotent method population is empty");
    let unconclusive = [WriteDelivery::Unconfirmed, WriteDelivery::Answered];
    let mut decisions = 0;
    for method in &methods {
        for failure in ALL_FAILURES {
            for delivery in unconclusive {
                let decision = policy
                    .decide(
                        &state,
                        RetryContext {
                            method,
                            failure,
                            delivery,
                            advice: RetryAdvice::Absent,
                            budget: MAX_CALL_DEADLINE,
                        },
                        &CeilingJitter,
                    )
                    .unwrap();
                assert_eq!(
                    decision,
                    RetryDecision::GiveUp { reason: RetryStop::UnsafeToRepeat },
                    "{method} {failure:?} {delivery:?} was retried"
                );
                decisions += 1;
            }
        }
    }
    assert_eq!(decisions, methods.len() * ALL_FAILURES.len() * unconclusive.len());
}

#[test]
fn retries_stop_one_short_of_the_attempt_ceiling() {
    let policy = BackoffPolicy::bounded();
    let mut state = BackoffState::new();
    let mut retries = 0;
    loop {
        let decision = policy
            .decide(
                &state,
                context(&Method::GET, ConnectionFailure::Timeout, RetryAdvice::Absent),
                &FixedJitter(0),
            )
            .unwrap();
        match decision {
            RetryDecision::Retry { after, retry } => {
                retries += 1;
                assert_eq!(retry, retries);
                state.record(after);
            }
            RetryDecision::GiveUp { reason } => {
                assert_eq!(reason, RetryStop::AttemptsExhausted);
                break;
            }
        }
    }
    assert_eq!(retries, MAX_RETRY_ATTEMPTS - 1);
    assert_eq!(retries + 1, MAX_RETRY_ATTEMPTS);
    assert_eq!(policy.max_retries(), MAX_RETRY_ATTEMPTS - 1);
}

#[test]
fn a_hostile_retry_after_cannot_exceed_the_single_wait_ceiling() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let hostile = [
        RetryAdvice::Wait { seconds: u64::MAX, clamped: false },
        RetryAdvice::Wait { seconds: u64::MAX / 2, clamped: false },
        RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS + 1, clamped: false },
        RetryAdvice::Wait { seconds: 1_000_000, clamped: true },
    ];
    let mut distinct = hostile.to_vec();
    distinct.dedup();
    assert_eq!(distinct.len(), hostile.len(), "the hostile advice table repeats a case");
    assert!(!hostile.is_empty(), "the hostile advice table is empty");
    for advice in hostile {
        let decision = policy
            .decide(
                &state,
                RetryContext {
                    method: &Method::GET,
                    failure: ConnectionFailure::RateLimited,
                    delivery: WriteDelivery::NeverSent,
                    advice,
                    budget: MAX_TOTAL_BACKOFF,
                },
                &CeilingJitter,
            )
            .unwrap();
        let after = match decision {
            RetryDecision::Retry { after, .. } => after,
            RetryDecision::GiveUp { reason } => panic!("{advice:?} was not retried: {reason:?}"),
        };
        assert!(after <= MAX_SINGLE_WAIT, "{advice:?} produced {after:?}");
        assert_eq!(after, MAX_SINGLE_WAIT);
    }
}

#[test]
fn a_single_wait_never_exceeds_the_remaining_call_budget() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let budgets =
        [Duration::from_secs(1), Duration::from_secs(7), MAX_CALL_DEADLINE / 2, MAX_CALL_DEADLINE];
    let mut distinct = budgets.to_vec();
    distinct.dedup();
    assert_eq!(distinct.len(), budgets.len(), "the budget table repeats a case");
    assert!(!budgets.is_empty(), "the budget table is empty");
    for budget in budgets {
        let decision = policy
            .decide(
                &state,
                RetryContext {
                    method: &Method::GET,
                    failure: ConnectionFailure::RateLimited,
                    delivery: WriteDelivery::NeverSent,
                    advice: RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true },
                    budget,
                },
                &CeilingJitter,
            )
            .unwrap();
        let after = match decision {
            RetryDecision::Retry { after, .. } => after,
            RetryDecision::GiveUp { reason } => {
                panic!("budget {budget:?} was not retried: {reason:?}")
            }
        };
        assert!(after <= budget, "budget {budget:?} produced {after:?}");
        assert_eq!(after, budget.min(MAX_SINGLE_WAIT));
    }
    let exhausted = policy
        .decide(
            &state,
            RetryContext {
                method: &Method::GET,
                failure: ConnectionFailure::RateLimited,
                delivery: WriteDelivery::NeverSent,
                advice: RetryAdvice::Absent,
                budget: Duration::ZERO,
            },
            &CeilingJitter,
        )
        .unwrap();
    assert_eq!(exhausted, RetryDecision::GiveUp { reason: RetryStop::DeadlineExhausted });
}
