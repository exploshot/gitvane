use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::contract::time::Clock;
use providers::transport::origin::InstanceOrigin;
use providers::transport::refresh::{
    MAX_REFRESH_CONCURRENCY, MAX_REFRESH_INTERVAL_SECONDS, MAX_REFRESH_TOPIC_BYTES,
    MAX_TRACKED_REFRESH_KEYS, MIN_REFRESH_INTERVAL_SECONDS, RefreshAdmission, RefreshKey,
    RefreshLimiter, RefreshRefusal,
};
use shared_errors::Error;
use shared_errors::Result;

const NOW_SECONDS: i64 = 1_700_000_000;
const INTERVAL_SECONDS: u64 = 60;

struct TestClock(AtomicI64);

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(NOW_SECONDS)))
    }

    fn set(&self, seconds: i64) {
        self.0.store(seconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

fn scope(account: &str) -> AccountScope {
    AccountScope::new(
        ProviderInstance::new(
            ProviderKind::GitHub,
            Deployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        ),
        AccountId::new(account).unwrap(),
    )
}

fn limiter(concurrency: usize, clock: Arc<TestClock>) -> RefreshLimiter {
    RefreshLimiter::new(concurrency, Duration::from_secs(INTERVAL_SECONDS), clock as Arc<dyn Clock>)
        .unwrap()
}

fn topic_key(topic: &str) -> RefreshKey {
    RefreshKey::new(&scope("42"), topic).unwrap()
}

fn assert_distinct(labels: &[&str]) {
    let mut seen: Vec<&str> = labels.to_vec();
    seen.sort_unstable();
    seen.dedup();
    assert!(!seen.is_empty(), "the case population is empty");
    assert_eq!(seen.len(), labels.len(), "the case population repeats an input");
}

#[test]
fn a_hostile_refresh_topic_is_refused() {
    let long = "a".repeat(MAX_REFRESH_TOPIC_BYTES + 1);
    let account = scope("42");
    let cases: Vec<(&str, &str)> = vec![
        ("empty", ""),
        ("over the byte ceiling", long.as_str()),
        ("embedded space", "pull requests"),
        ("header injection", "pulls\nHost: evil"),
        ("nul byte", "pulls\u{0}"),
        ("key separator collision", "pulls\u{1f}collision"),
        ("non ascii", "pulls\u{00e9}"),
    ];
    let labels: Vec<&str> = cases.iter().map(|(label, _)| *label).collect();
    assert_distinct(&labels);
    let accepted: Vec<&str> = cases
        .iter()
        .filter(|(_, topic)| RefreshKey::new(&account, topic).is_ok())
        .map(|(label, _)| *label)
        .collect();
    assert!(accepted.is_empty(), "hostile topics accepted: {accepted:?}");
    assert!(RefreshKey::new(&account, "pull-requests").is_ok());
    assert!(RefreshKey::new(&account, &"a".repeat(MAX_REFRESH_TOPIC_BYTES)).is_ok());
}

#[test]
fn a_second_refresh_inside_the_interval_is_refused() {
    let clock = TestClock::new();
    let limiter = limiter(MAX_REFRESH_CONCURRENCY, Arc::clone(&clock));
    let key = topic_key("pull-requests");
    let first = limiter.admit(&key).unwrap();
    assert!(matches!(first, RefreshAdmission::Granted(_)), "the first refresh must be admitted");
    drop(first);
    clock.set(NOW_SECONDS + 1);
    let second = limiter.admit(&key).unwrap();
    let RefreshAdmission::Refused(reason) = second else {
        panic!("expected a refusal inside the interval");
    };
    assert_eq!(reason, RefreshRefusal::TooSoon { retry_in_seconds: INTERVAL_SECONDS - 1 });
    clock.set(NOW_SECONDS + INTERVAL_SECONDS as i64);
    let admitted = limiter.admit(&key).unwrap();
    assert!(
        matches!(admitted, RefreshAdmission::Granted(_)),
        "the interval elapsed but the refresh was refused"
    );
}

#[test]
fn a_backwards_clock_cannot_extend_the_refusal_beyond_the_interval() {
    let clock = TestClock::new();
    let limiter = limiter(MAX_REFRESH_CONCURRENCY, Arc::clone(&clock));
    let key = topic_key("pull-requests");
    drop(limiter.admit(&key).unwrap());
    let skews = [-1_i64, -60, -3_600, -86_400];
    let mut distinct = skews.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), skews.len(), "the skew population repeats a value");
    assert!(
        skews.iter().any(|skew| skew.unsigned_abs() >= INTERVAL_SECONDS),
        "no skew reaches past a whole interval"
    );
    let mut unbounded = Vec::new();
    for skew in skews {
        clock.set(NOW_SECONDS + skew);
        let breached = match limiter.admit(&key).unwrap() {
            RefreshAdmission::Refused(RefreshRefusal::TooSoon { retry_in_seconds }) => {
                retry_in_seconds > INTERVAL_SECONDS
            }
            RefreshAdmission::Refused(RefreshRefusal::Saturated { .. })
            | RefreshAdmission::Granted(_) => true,
        };
        if breached {
            unbounded.push(skew);
        }
    }
    assert!(unbounded.is_empty(), "unbounded refusal at skews {unbounded:?}");
}

#[test]
fn refreshes_beyond_the_concurrency_ceiling_are_refused_without_waiting() {
    let clock = TestClock::new();
    let limiter = limiter(1, Arc::clone(&clock));
    let held = limiter.admit(&topic_key("pull-requests")).unwrap();
    assert!(matches!(held, RefreshAdmission::Granted(_)), "the first refresh must be admitted");
    assert_eq!(limiter.in_flight(), 1);
    let blocked = limiter.admit(&topic_key("check-runs")).unwrap();
    let RefreshAdmission::Refused(reason) = blocked else {
        panic!("expected the concurrency ceiling to refuse a second refresh");
    };
    assert_eq!(reason, RefreshRefusal::Saturated { in_flight: 1 });
    drop(held);
    assert_eq!(limiter.in_flight(), 0);
    let admitted = limiter.admit(&topic_key("check-runs")).unwrap();
    assert!(matches!(admitted, RefreshAdmission::Granted(_)), "the released permit was not reused");
}

#[test]
fn every_permit_is_saturated_before_admission_is_refused() {
    let clock = TestClock::new();
    let limiter = limiter(MAX_REFRESH_CONCURRENCY, Arc::clone(&clock));
    let mut held = Vec::new();
    for index in 0..MAX_REFRESH_CONCURRENCY {
        let topic = format!("topic-{index}");
        match limiter.admit(&topic_key(&topic)).unwrap() {
            RefreshAdmission::Granted(lease) => held.push(lease),
            RefreshAdmission::Refused(reason) => panic!("{topic} was refused: {reason:?}"),
        }
    }
    assert_eq!(held.len(), MAX_REFRESH_CONCURRENCY, "the permit population is not the ceiling");
    assert_eq!(limiter.in_flight(), MAX_REFRESH_CONCURRENCY);
    let overflow = limiter.admit(&topic_key("overflow")).unwrap();
    let RefreshAdmission::Refused(reason) = overflow else {
        panic!("a saturated limiter admitted an extra refresh");
    };
    assert_eq!(reason, RefreshRefusal::Saturated { in_flight: MAX_REFRESH_CONCURRENCY });
    drop(held);
    assert_eq!(limiter.in_flight(), 0);
}

#[test]
fn distinct_topics_hold_independent_intervals() {
    let clock = TestClock::new();
    let limiter = limiter(MAX_REFRESH_CONCURRENCY, Arc::clone(&clock));
    let topics = ["pull-requests", "check-runs", "reviews", "issues"];
    assert_distinct(&topics);
    assert!(
        topics.len() >= MAX_REFRESH_CONCURRENCY,
        "the topic population cannot exercise every permit"
    );
    let mut refused = Vec::new();
    for topic in topics {
        match limiter.admit(&topic_key(topic)).unwrap() {
            RefreshAdmission::Granted(lease) => drop(lease),
            RefreshAdmission::Refused(_) => refused.push(topic),
        }
    }
    assert!(refused.is_empty(), "independent topics refused: {refused:?}");
    let mut repeats = Vec::new();
    for topic in topics {
        if matches!(limiter.admit(&topic_key(topic)).unwrap(), RefreshAdmission::Granted(_)) {
            repeats.push(topic);
        }
    }
    assert!(repeats.is_empty(), "topics admitted twice inside the interval: {repeats:?}");
}

#[test]
fn limiter_bounds_are_validated() {
    let clock = TestClock::new() as Arc<dyn Clock>;
    let cases: Vec<(&str, usize, Duration)> = vec![
        ("no concurrency", 0, Duration::from_secs(INTERVAL_SECONDS)),
        (
            "beyond the concurrency ceiling",
            MAX_REFRESH_CONCURRENCY + 1,
            Duration::from_secs(INTERVAL_SECONDS),
        ),
        ("below the interval floor", 1, Duration::from_secs(MIN_REFRESH_INTERVAL_SECONDS - 1)),
        ("beyond the interval ceiling", 1, Duration::from_secs(MAX_REFRESH_INTERVAL_SECONDS + 1)),
        ("sub-second precision", 1, Duration::from_millis(60_500)),
    ];
    let labels: Vec<&str> = cases.iter().map(|(label, _, _)| *label).collect();
    assert_distinct(&labels);
    assert!(
        cases.iter().any(|(_, concurrency, _)| *concurrency != 1),
        "no case exercises a concurrency bound"
    );
    assert!(
        cases.iter().any(|(_, concurrency, _)| *concurrency == 1),
        "no case exercises an interval bound"
    );
    let accepted: Vec<&str> = cases
        .iter()
        .filter(|(_, concurrency, interval)| {
            RefreshLimiter::new(*concurrency, *interval, Arc::clone(&clock)).is_ok()
        })
        .map(|(label, _, _)| *label)
        .collect();
    assert!(accepted.is_empty(), "out-of-range limiters accepted: {accepted:?}");
    assert!(
        RefreshLimiter::new(
            MAX_REFRESH_CONCURRENCY,
            Duration::from_secs(MIN_REFRESH_INTERVAL_SECONDS),
            Arc::clone(&clock),
        )
        .is_ok()
    );
}

#[test]
fn a_released_permit_does_not_restart_the_interval() {
    let clock = TestClock::new();
    let limiter = limiter(1, Arc::clone(&clock));
    let key = topic_key("pull-requests");
    let first = limiter.admit(&key).unwrap();
    assert!(matches!(first, RefreshAdmission::Granted(_)), "the first refresh must be admitted");
    drop(first);
    let second = limiter.admit(&key).unwrap();
    let RefreshAdmission::Refused(reason) = second else {
        panic!("expected a refusal inside the interval");
    };
    assert_eq!(reason, RefreshRefusal::TooSoon { retry_in_seconds: INTERVAL_SECONDS });
    assert_eq!(limiter.in_flight(), 0);
}

#[test]
fn a_full_refresh_history_refuses_new_keys_until_intervals_expire() {
    let clock = TestClock::new();
    let limiter = limiter(1, Arc::clone(&clock));
    let topics: Vec<String> =
        (0..MAX_TRACKED_REFRESH_KEYS).map(|index| format!("topic-{index}")).collect();
    assert!(topics.len() >= 2, "the tracked key population is too small");
    for topic in &topics {
        match limiter.admit(&topic_key(topic)).unwrap() {
            RefreshAdmission::Granted(lease) => drop(lease),
            RefreshAdmission::Refused(reason) => panic!("{topic} was refused: {reason:?}"),
        }
    }
    assert!(matches!(limiter.admit(&topic_key("overflow")), Err(Error::Validation { .. })));
    assert!(matches!(
        limiter.admit(&topic_key(&topics[0])).unwrap(),
        RefreshAdmission::Refused(RefreshRefusal::TooSoon { .. })
    ));
    clock.set(NOW_SECONDS + INTERVAL_SECONDS as i64);
    assert!(matches!(limiter.admit(&topic_key("overflow")).unwrap(), RefreshAdmission::Granted(_)));
}
