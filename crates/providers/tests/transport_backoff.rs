use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::time::{SleepFuture, Sleeper};
use providers::transport::backoff::{
    idempotent_method, safe_to_repeat, BackoffPolicy, BackoffState, RetryContext, RetryDecision,
    RetrySchedule, RetryStop, BASE_BACKOFF, MAX_CALL_DEADLINE, MAX_EXPONENTIAL_BACKOFF,
    MAX_RETRY_ATTEMPTS, MAX_SINGLE_WAIT, MAX_TOTAL_BACKOFF,
};
use providers::transport::diagnostics::{ConnectionFailure, WriteDelivery};
use providers::transport::jitter::Jitter;
use providers::transport::rate_limit::{RetryAdvice, MAX_RETRY_AFTER_SECONDS};
use reqwest::Method;
use shared_errors::Result;

const ALL_FAILURES: [ConnectionFailure; 13] = [
    ConnectionFailure::Dns,
    ConnectionFailure::Timeout,
    ConnectionFailure::Trust,
    ConnectionFailure::Proxy,
    ConnectionFailure::Routing,
    ConnectionFailure::Redirect,
    ConnectionFailure::Authentication,
    ConnectionFailure::Authorization,
    ConnectionFailure::RateLimited,
    ConnectionFailure::UnsupportedVersion,
    ConnectionFailure::ServerUnavailable,
    ConnectionFailure::Protocol,
    ConnectionFailure::Unclassified,
];

const ALL_DELIVERIES: [WriteDelivery; 3] =
    [WriteDelivery::NeverSent, WriteDelivery::Unconfirmed, WriteDelivery::Answered];

fn failure_index(failure: ConnectionFailure) -> usize {
    match failure {
        ConnectionFailure::Dns => 0,
        ConnectionFailure::Timeout => 1,
        ConnectionFailure::Trust => 2,
        ConnectionFailure::Proxy => 3,
        ConnectionFailure::Routing => 4,
        ConnectionFailure::Redirect => 5,
        ConnectionFailure::Authentication => 6,
        ConnectionFailure::Authorization => 7,
        ConnectionFailure::RateLimited => 8,
        ConnectionFailure::UnsupportedVersion => 9,
        ConnectionFailure::ServerUnavailable => 10,
        ConnectionFailure::Protocol => 11,
        ConnectionFailure::Unclassified => 12,
    }
}

fn delivery_index(delivery: WriteDelivery) -> usize {
    match delivery {
        WriteDelivery::NeverSent => 0,
        WriteDelivery::Unconfirmed => 1,
        WriteDelivery::Answered => 2,
    }
}

fn contiguous(indices: &mut Vec<usize>) -> bool {
    indices.sort_unstable();
    indices.dedup();
    indices.iter().copied().eq(0..indices.len())
}

fn assert_failure_population() {
    let mut indices: Vec<usize> = ALL_FAILURES.iter().map(|f| failure_index(*f)).collect();
    let population = indices.len();
    assert!(population > 0, "the failure population is empty");
    assert!(contiguous(&mut indices), "the failure population repeats or skips a variant");
    assert_eq!(indices.len(), population, "the failure population repeats a variant");
}

fn assert_delivery_population() {
    let mut indices: Vec<usize> = ALL_DELIVERIES.iter().map(|d| delivery_index(*d)).collect();
    let population = indices.len();
    assert!(population > 0, "the delivery population is empty");
    assert!(contiguous(&mut indices), "the delivery population repeats or skips a variant");
    assert_eq!(indices.len(), population, "the delivery population repeats a variant");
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

struct OverrunJitter;

impl Jitter for OverrunJitter {
    fn millis_upto(&self, ceiling_millis: u64) -> Result<u64> {
        Ok(ceiling_millis.saturating_add(1))
    }
}

#[derive(Default)]
struct RecordingSleeper {
    slept: Mutex<Vec<Duration>>,
    calls: AtomicU64,
}

impl Sleeper for RecordingSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.slept.lock().unwrap().push(duration);
        Box::pin(async {})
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
fn only_idempotent_methods_may_repeat_a_request_that_reached_the_provider() {
    let table = method_table();
    assert_method_population(&table);
    let misjudged: Vec<&Method> = table
        .iter()
        .filter(|(method, idempotent)| idempotent_method(method) != *idempotent)
        .map(|(method, _)| method)
        .collect();
    assert!(misjudged.is_empty(), "misclassified methods: {misjudged:?}");
}

#[test]
fn a_connection_failure_states_whether_the_request_left_the_client() {
    assert_failure_population();
    assert_delivery_population();
    let expectations: Vec<(ConnectionFailure, WriteDelivery)> = vec![
        (ConnectionFailure::Dns, WriteDelivery::NeverSent),
        (ConnectionFailure::Trust, WriteDelivery::NeverSent),
        (ConnectionFailure::Proxy, WriteDelivery::NeverSent),
        (ConnectionFailure::Routing, WriteDelivery::NeverSent),
        (ConnectionFailure::Timeout, WriteDelivery::Unconfirmed),
        (ConnectionFailure::Protocol, WriteDelivery::Unconfirmed),
        (ConnectionFailure::ServerUnavailable, WriteDelivery::Unconfirmed),
        (ConnectionFailure::Redirect, WriteDelivery::Answered),
        (ConnectionFailure::Authentication, WriteDelivery::Answered),
        (ConnectionFailure::Authorization, WriteDelivery::Answered),
        (ConnectionFailure::RateLimited, WriteDelivery::Answered),
        (ConnectionFailure::UnsupportedVersion, WriteDelivery::Answered),
        (ConnectionFailure::Unclassified, WriteDelivery::Unconfirmed),
    ];
    let mut listed: Vec<usize> =
        expectations.iter().map(|(failure, _)| failure_index(*failure)).collect();
    assert!(contiguous(&mut listed), "the delivery table skips or repeats a failure");
    assert_eq!(listed.len(), ALL_FAILURES.len(), "the delivery table misses a failure");
    let mut classes: Vec<usize> =
        expectations.iter().map(|(_, delivery)| delivery_index(*delivery)).collect();
    assert!(contiguous(&mut classes), "the delivery table skips a delivery class");
    assert_eq!(classes.len(), ALL_DELIVERIES.len(), "the delivery table misses a delivery class");
    let wrong: Vec<&ConnectionFailure> = expectations
        .iter()
        .filter(|(failure, delivery)| failure.delivery() != *delivery)
        .map(|(failure, _)| failure)
        .collect();
    assert!(wrong.is_empty(), "misclassified deliveries: {wrong:?}");
}

#[test]
fn a_write_is_only_repeated_when_it_provably_never_left_the_client() {
    let table = method_table();
    assert_method_population(&table);
    assert_delivery_population();
    let expectations: Vec<(Method, WriteDelivery, bool)> = vec![
        (Method::GET, WriteDelivery::Unconfirmed, true),
        (Method::HEAD, WriteDelivery::Answered, true),
        (Method::PUT, WriteDelivery::Unconfirmed, true),
        (Method::DELETE, WriteDelivery::Unconfirmed, true),
        (Method::POST, WriteDelivery::NeverSent, true),
        (Method::PATCH, WriteDelivery::NeverSent, true),
        (Method::CONNECT, WriteDelivery::NeverSent, true),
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
    assert_failure_population();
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
fn only_retryable_failures_are_retried() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    assert_failure_population();
    let retryable: Vec<ConnectionFailure> =
        ALL_FAILURES.into_iter().filter(|failure| failure.retryable()).collect();
    let terminal: Vec<ConnectionFailure> =
        ALL_FAILURES.into_iter().filter(|failure| !failure.retryable()).collect();
    assert!(!retryable.is_empty(), "no failure is retryable");
    assert!(!terminal.is_empty(), "no failure is terminal");
    assert_eq!(retryable.len() + terminal.len(), ALL_FAILURES.len());
    for failure in &terminal {
        let decision = policy
            .decide(&state, context(&Method::GET, *failure, RetryAdvice::Absent), &CeilingJitter)
            .unwrap();
        assert_eq!(
            decision,
            RetryDecision::GiveUp { reason: RetryStop::NotRetryable },
            "{failure:?} was retried"
        );
    }
    for failure in &retryable {
        let decision = policy
            .decide(&state, context(&Method::GET, *failure, RetryAdvice::Absent), &CeilingJitter)
            .unwrap();
        assert!(matches!(decision, RetryDecision::Retry { .. }), "{failure:?} was not retried");
    }
}

#[test]
fn the_exponential_ceiling_doubles_and_saturates_on_a_large_attempt_count() {
    let policy = BackoffPolicy::bounded();
    let expected =
        [BASE_BACKOFF, BASE_BACKOFF * 2, BASE_BACKOFF * 4, BASE_BACKOFF * 8, BASE_BACKOFF * 16];
    let mut distinct = expected.to_vec();
    distinct.dedup();
    assert_eq!(distinct.len(), expected.len(), "the ceiling series repeats a step");
    assert!(expected.len() > 1, "the ceiling series does not grow");
    for (retries, want) in expected.iter().enumerate() {
        assert_eq!(policy.ceiling_for(retries as u32), *want, "ceiling at retry {retries}");
    }
    assert_eq!(policy.ceiling_for(u32::MAX), MAX_EXPONENTIAL_BACKOFF);
    assert_eq!(policy.ceiling_for(1_000_000), MAX_EXPONENTIAL_BACKOFF);
    assert!(policy.ceiling_for(u32::MAX) <= MAX_EXPONENTIAL_BACKOFF);
}

#[test]
fn full_jitter_never_exceeds_the_exponential_ceiling() {
    let policy = BackoffPolicy::bounded();
    let mut state = BackoffState::new();
    let mut observed = Vec::new();
    while let RetryDecision::Retry { after, retry } = policy
        .decide(
            &state,
            context(&Method::GET, ConnectionFailure::Timeout, RetryAdvice::Absent),
            &CeilingJitter,
        )
        .unwrap()
    {
        observed.push((retry - 1, after));
        state.record(after);
    }
    assert_eq!(
        observed.len(),
        policy.max_retries() as usize,
        "the observed retry population is not the policy ceiling"
    );
    assert!(!observed.is_empty(), "no retry was granted");
    for (retries, after) in &observed {
        assert_eq!(*after, policy.ceiling_for(*retries), "retry {retries} exceeded its ceiling");
        assert!(*after <= MAX_EXPONENTIAL_BACKOFF);
    }
}

#[test]
fn a_zero_draw_yields_no_exponential_wait() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let decision = policy
        .decide(
            &state,
            context(&Method::GET, ConnectionFailure::Timeout, RetryAdvice::Absent),
            &FixedJitter(0),
        )
        .unwrap();
    assert_eq!(decision, RetryDecision::Retry { after: Duration::ZERO, retry: 1 });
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
fn a_rejected_retry_after_cannot_shorten_the_jittered_wait() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let rejections = [RetryAdvice::Rejected, RetryAdvice::Absent];
    let mut distinct = rejections.to_vec();
    distinct.dedup();
    assert_eq!(distinct.len(), rejections.len(), "the unusable advice table repeats a case");
    assert!(!rejections.is_empty(), "the unusable advice table is empty");
    for advice in rejections {
        assert_eq!(advice.seconds(), None, "{advice:?} carries a wait");
        let decision = policy
            .decide(
                &state,
                context(&Method::GET, ConnectionFailure::RateLimited, advice),
                &CeilingJitter,
            )
            .unwrap();
        let after = match decision {
            RetryDecision::Retry { after, .. } => after,
            RetryDecision::GiveUp { reason } => panic!("{advice:?} was not retried: {reason:?}"),
        };
        assert_eq!(after, policy.ceiling_for(0), "{advice:?} shortened the wait");
    }
}

#[test]
fn a_server_retry_after_raises_the_wait_above_the_jittered_draw() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let decision = policy
        .decide(
            &state,
            context(
                &Method::GET,
                ConnectionFailure::RateLimited,
                RetryAdvice::Wait { seconds: 120, clamped: false },
            ),
            &FixedJitter(0),
        )
        .unwrap();
    let after = match decision {
        RetryDecision::Retry { after, .. } => after,
        RetryDecision::GiveUp { reason } => panic!("expected a retry: {reason:?}"),
    };
    assert_eq!(after, Duration::from_secs(120));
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

#[test]
fn the_total_wait_ceiling_stops_the_schedule() {
    let policy = BackoffPolicy::bounded();
    let mut state = BackoffState::new();
    state.record(MAX_TOTAL_BACKOFF);
    let decision = policy
        .decide(
            &state,
            context(&Method::GET, ConnectionFailure::Timeout, RetryAdvice::Absent),
            &CeilingJitter,
        )
        .unwrap();
    assert_eq!(decision, RetryDecision::GiveUp { reason: RetryStop::TotalWaitExhausted });
}

#[test]
fn a_jitter_source_above_the_ceiling_is_refused() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let outcome = policy.decide(
        &state,
        context(&Method::GET, ConnectionFailure::Timeout, RetryAdvice::Absent),
        &OverrunJitter,
    );
    assert!(outcome.is_err(), "an overrunning jitter source was accepted");
}

#[tokio::test]
async fn the_schedule_sleeps_exactly_the_decided_duration() {
    let sleeper = Arc::new(RecordingSleeper::default());
    let policy = BackoffPolicy::bounded();
    let mut schedule = RetrySchedule::new(
        policy,
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::new(CeilingJitter),
    );
    let mut waits = Vec::new();
    loop {
        let decision = schedule
            .wait_for_retry(context(
                &Method::GET,
                ConnectionFailure::ServerUnavailable,
                RetryAdvice::Absent,
            ))
            .await
            .unwrap();
        match decision {
            RetryDecision::Retry { after, .. } => waits.push(after),
            RetryDecision::GiveUp { reason } => {
                assert_eq!(reason, RetryStop::AttemptsExhausted);
                break;
            }
        }
    }
    let slept = sleeper.slept.lock().unwrap().clone();
    assert_eq!(
        waits.len(),
        policy.max_retries() as usize,
        "the granted retry population is not the policy ceiling"
    );
    assert!(!waits.is_empty(), "no retry was granted");
    assert_eq!(slept, waits);
    assert_eq!(sleeper.calls.load(Ordering::SeqCst) as usize, waits.len());
}

#[tokio::test]
async fn the_schedule_never_sleeps_for_a_write_that_may_have_been_processed() {
    let sleeper = Arc::new(RecordingSleeper::default());
    let mut schedule = RetrySchedule::new(
        BackoffPolicy::bounded(),
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::new(CeilingJitter),
    );
    let methods = non_idempotent();
    assert!(!methods.is_empty(), "the non-idempotent method population is empty");
    for method in &methods {
        let decision = schedule
            .wait_for_retry(RetryContext {
                method,
                failure: ConnectionFailure::ServerUnavailable,
                delivery: WriteDelivery::Unconfirmed,
                advice: RetryAdvice::Absent,
                budget: MAX_CALL_DEADLINE,
            })
            .await
            .unwrap();
        assert_eq!(
            decision,
            RetryDecision::GiveUp { reason: RetryStop::UnsafeToRepeat },
            "{method} was retried"
        );
    }
    assert_eq!(sleeper.calls.load(Ordering::SeqCst), 0);
    assert!(sleeper.slept.lock().unwrap().is_empty());
}
