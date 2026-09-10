use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::time::{SleepFuture, Sleeper};
use providers::transport::backoff::{
    retryable_method, BackoffPolicy, BackoffState, RetryDecision, RetrySchedule, RetryStop,
    BASE_BACKOFF, MAX_EXPONENTIAL_BACKOFF, MAX_RETRY_ATTEMPTS, MAX_SINGLE_WAIT, MAX_TOTAL_BACKOFF,
};
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::jitter::Jitter;
use providers::transport::rate_limit::{RetryAdvice, RetryRejection, MAX_RETRY_AFTER_SECONDS};
use reqwest::Method;
use shared_errors::Result;

const ALL_FAILURES: [ConnectionFailure; 12] = [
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
];

fn diagnostics_source() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/transport/diagnostics.rs"))
        .unwrap()
}

fn backoff_source() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/transport/backoff.rs"))
        .unwrap()
}

fn connection_failure_population() -> usize {
    let text = diagnostics_source();
    let needle = "pub enum ConnectionFailure {";
    let block = text.split("\n\n").find(|block| block.contains(needle)).unwrap();
    block.lines().filter(|line| line.starts_with("    ") && line.ends_with(',')).count()
}

fn retryable_method_population() -> usize {
    let text = backoff_source();
    let needle = "pub fn retryable_method(method: &Method) -> bool {";
    let block = text.split("\n\n").find(|block| block.contains(needle)).unwrap();
    block.lines().filter(|line| line.contains("Method::")).count()
}

fn retryable_failure_population() -> usize {
    let text = diagnostics_source();
    let needle = "pub fn retryable(self) -> bool {";
    let block = text.split("\n\n").find(|block| block.contains(needle)).unwrap();
    block
        .lines()
        .filter(|line| line.trim_start().starts_with("matches!"))
        .flat_map(|line| line.matches("Self::"))
        .count()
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

fn safe_methods() -> Vec<Method> {
    vec![Method::GET, Method::HEAD, Method::OPTIONS, Method::TRACE]
}

fn unsafe_methods() -> Vec<Method> {
    vec![Method::POST, Method::PUT, Method::PATCH, Method::DELETE, Method::CONNECT]
}

#[test]
fn every_safe_method_is_retryable_and_every_other_method_is_not() {
    let safe = safe_methods();
    let unsafe_set = unsafe_methods();
    assert_eq!(safe.len(), retryable_method_population(), "safe method population drifted");
    assert!(
        unsafe_set.iter().all(|method| !safe.contains(method)),
        "unsafe methods overlap the safe set: {unsafe_set:?}"
    );
    let refused: Vec<&Method> = safe.iter().filter(|method| !retryable_method(method)).collect();
    assert!(refused.is_empty(), "safe methods refused: {refused:?}");
    let admitted: Vec<&Method> =
        unsafe_set.iter().filter(|method| retryable_method(method)).collect();
    assert!(admitted.is_empty(), "unsafe methods admitted: {admitted:?}");
}

#[test]
fn a_mutating_method_is_never_retried_whatever_the_failure() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let methods = unsafe_methods();
    assert!(
        methods.iter().all(|method| !retryable_method(method)),
        "unsafe method population contains a retryable method: {methods:?}"
    );
    assert_eq!(ALL_FAILURES.len(), connection_failure_population(), "failure population drifted");
    let mut decisions = 0;
    for method in &methods {
        for failure in ALL_FAILURES {
            let decision = policy
                .decide(&state, method, failure, RetryAdvice::Absent, &CeilingJitter)
                .unwrap();
            assert_eq!(
                decision,
                RetryDecision::GiveUp { reason: RetryStop::MutatingRequest },
                "{method} {failure:?} was retried"
            );
            decisions += 1;
        }
    }
    assert_eq!(decisions, methods.len() * ALL_FAILURES.len());
}

#[test]
fn only_retryable_failures_are_retried() {
    let policy = BackoffPolicy::bounded();
    let state = BackoffState::new();
    let retryable: Vec<ConnectionFailure> =
        ALL_FAILURES.into_iter().filter(|failure| failure.retryable()).collect();
    let terminal: Vec<ConnectionFailure> =
        ALL_FAILURES.into_iter().filter(|failure| !failure.retryable()).collect();
    assert_eq!(retryable.len(), retryable_failure_population(), "retryable population drifted");
    assert_eq!(
        terminal.len(),
        connection_failure_population() - retryable_failure_population(),
        "terminal population drifted"
    );
    for failure in &terminal {
        let decision = policy
            .decide(&state, &Method::GET, *failure, RetryAdvice::Absent, &CeilingJitter)
            .unwrap();
        assert_eq!(
            decision,
            RetryDecision::GiveUp { reason: RetryStop::NotRetryable },
            "{failure:?} was retried"
        );
    }
    for failure in &retryable {
        let decision = policy
            .decide(&state, &Method::GET, *failure, RetryAdvice::Absent, &CeilingJitter)
            .unwrap();
        assert!(matches!(decision, RetryDecision::Retry { .. }), "{failure:?} was not retried");
    }
}

#[test]
fn the_exponential_ceiling_doubles_and_saturates_on_a_large_attempt_count() {
    let policy = BackoffPolicy::bounded();
    let expected =
        [BASE_BACKOFF, BASE_BACKOFF * 2, BASE_BACKOFF * 4, BASE_BACKOFF * 8, BASE_BACKOFF * 16];
    assert!(expected.len() >= 5, "ceiling series population is {}", expected.len());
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
    while let RetryDecision::Retry { after, .. } = policy
        .decide(
            &state,
            &Method::GET,
            ConnectionFailure::Timeout,
            RetryAdvice::Absent,
            &CeilingJitter,
        )
        .unwrap()
    {
        observed.push((state.retries(), after));
        state.record(after);
    }
    assert!(observed.len() >= 3, "observed retry population is {}", observed.len());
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
            &Method::GET,
            ConnectionFailure::Timeout,
            RetryAdvice::Absent,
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
                &Method::GET,
                ConnectionFailure::Timeout,
                RetryAdvice::Absent,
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
    assert!(hostile.len() >= 4, "hostile advice population is {}", hostile.len());
    for advice in hostile {
        let decision = policy
            .decide(&state, &Method::GET, ConnectionFailure::RateLimited, advice, &CeilingJitter)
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
    let rejections = [
        RetryAdvice::Rejected { reason: RetryRejection::Empty },
        RetryAdvice::Rejected { reason: RetryRejection::Negative },
        RetryAdvice::Rejected { reason: RetryRejection::NotNumeric },
        RetryAdvice::Absent,
    ];
    assert!(rejections.len() >= 4, "rejection population is {}", rejections.len());
    for advice in rejections {
        let decision = policy
            .decide(&state, &Method::GET, ConnectionFailure::RateLimited, advice, &CeilingJitter)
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
            &Method::GET,
            ConnectionFailure::RateLimited,
            RetryAdvice::Wait { seconds: 120, clamped: false },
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
fn the_total_wait_ceiling_stops_the_schedule() {
    let policy = BackoffPolicy::bounded();
    let mut state = BackoffState::new();
    state.record(MAX_TOTAL_BACKOFF);
    let decision = policy
        .decide(
            &state,
            &Method::GET,
            ConnectionFailure::Timeout,
            RetryAdvice::Absent,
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
        &Method::GET,
        ConnectionFailure::Timeout,
        RetryAdvice::Absent,
        &OverrunJitter,
    );
    assert!(outcome.is_err(), "an overrunning jitter source was accepted");
}

#[tokio::test]
async fn the_schedule_sleeps_exactly_the_decided_duration() {
    let sleeper = Arc::new(RecordingSleeper::default());
    let mut schedule = RetrySchedule::new(
        BackoffPolicy::bounded(),
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::new(CeilingJitter),
    );
    let mut waits = Vec::new();
    loop {
        let decision = schedule
            .wait_for_retry(&Method::GET, ConnectionFailure::ServerUnavailable, RetryAdvice::Absent)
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
    assert!(waits.len() >= 3, "granted retry population is {}", waits.len());
    assert_eq!(slept, waits);
    assert_eq!(sleeper.calls.load(Ordering::SeqCst) as usize, waits.len());
    assert_eq!(schedule.retries() as usize, waits.len());
    assert_eq!(schedule.waited(), waits.iter().copied().sum::<Duration>());
}

#[tokio::test]
async fn the_schedule_never_sleeps_for_a_mutating_request() {
    let sleeper = Arc::new(RecordingSleeper::default());
    let mut schedule = RetrySchedule::new(
        BackoffPolicy::bounded(),
        Arc::clone(&sleeper) as Arc<dyn Sleeper>,
        Arc::new(CeilingJitter),
    );
    let methods = unsafe_methods();
    assert!(methods.len() >= 5, "unsafe method population is {}", methods.len());
    for method in &methods {
        let decision = schedule
            .wait_for_retry(method, ConnectionFailure::ServerUnavailable, RetryAdvice::Absent)
            .await
            .unwrap();
        assert_eq!(
            decision,
            RetryDecision::GiveUp { reason: RetryStop::MutatingRequest },
            "{method} was retried"
        );
    }
    assert_eq!(sleeper.calls.load(Ordering::SeqCst), 0);
    assert!(sleeper.slept.lock().unwrap().is_empty());
    assert_eq!(schedule.retries(), 0);
}
