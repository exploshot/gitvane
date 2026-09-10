use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::contract::time::Clock;
use providers::transport::origin::InstanceOrigin;
use providers::transport::refresh::{
    RefreshAdmission, RefreshKey, RefreshLimiter, RefreshRefusal, MAX_REFRESH_CONCURRENCY,
    MAX_REFRESH_INTERVAL_SECONDS, MAX_REFRESH_TOPIC_BYTES, MIN_REFRESH_INTERVAL_SECONDS,
};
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

#[test]
fn a_hostile_refresh_topic_is_refused() {
    let long = "a".repeat(MAX_REFRESH_TOPIC_BYTES + 1);
    let account = scope("42");
    let refused = [
        RefreshKey::new(&account, ""),
        RefreshKey::new(&account, &long),
        RefreshKey::new(&account, "pull requests"),
        RefreshKey::new(&account, "pulls\nHost: evil"),
        RefreshKey::new(&account, "pulls\u{0}"),
        RefreshKey::new(&account, "pulls\u{1f}collision"),
        RefreshKey::new(&account, "pulls\u{00e9}"),
    ];
    assert!(refused.len() >= 7, "hostile topic population is {}", refused.len());
    let accepted: Vec<usize> = refused
        .iter()
        .enumerate()
        .filter(|(_, outcome)| outcome.is_ok())
        .map(|(index, _)| index)
        .collect();
    assert!(accepted.is_empty(), "hostile topics accepted at {accepted:?}");
    assert!(RefreshKey::new(&account, "pull-requests").is_ok());
    assert!(RefreshKey::new(&account, &"a".repeat(MAX_REFRESH_TOPIC_BYTES)).is_ok());
}

#[tokio::test]
async fn a_second_refresh_inside_the_interval_is_refused() {
    let clock = TestClock::new();
    let limiter = limiter(MAX_REFRESH_CONCURRENCY, Arc::clone(&clock));
    let key = topic_key("pull-requests");
    let first = limiter.admit(&key).await.unwrap();
    assert!(matches!(first, RefreshAdmission::Granted(_)), "the first refresh must be admitted");
    drop(first);
    clock.set(NOW_SECONDS + 1);
    let second = limiter.admit(&key).await.unwrap();
    let RefreshAdmission::Refused(reason) = second else {
        panic!("expected a refusal inside the interval");
    };
    assert_eq!(reason, RefreshRefusal::TooSoon { retry_in_seconds: INTERVAL_SECONDS - 1 });
    clock.set(NOW_SECONDS + INTERVAL_SECONDS as i64);
    let admitted = limiter.admit(&key).await.unwrap();
    assert!(
        matches!(admitted, RefreshAdmission::Granted(_)),
        "the interval elapsed but the refresh was refused"
    );
}

#[tokio::test]
async fn a_backwards_clock_cannot_extend_the_refusal_beyond_the_interval() {
    let clock = TestClock::new();
    let limiter = limiter(MAX_REFRESH_CONCURRENCY, Arc::clone(&clock));
    let key = topic_key("pull-requests");
    drop(limiter.admit(&key).await.unwrap());
    let skews = [-1_i64, -60, -3_600, -86_400];
    assert!(skews.len() >= 4, "backwards skew population is {}", skews.len());
    let mut unbounded = Vec::new();
    for skew in skews {
        clock.set(NOW_SECONDS + skew);
        let breached = match limiter.admit(&key).await.unwrap() {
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

#[tokio::test]
async fn refreshes_beyond_the_concurrency_ceiling_are_refused() {
    let clock = TestClock::new();
    let limiter = limiter(1, Arc::clone(&clock));
    let held = limiter.admit(&topic_key("pull-requests")).await.unwrap();
    assert!(matches!(held, RefreshAdmission::Granted(_)), "the first refresh must be admitted");
    assert_eq!(limiter.in_flight(), 1);
    let blocked = limiter.admit(&topic_key("check-runs")).await.unwrap();
    let RefreshAdmission::Refused(reason) = blocked else {
        panic!("expected the concurrency ceiling to refuse a second refresh");
    };
    assert_eq!(reason, RefreshRefusal::Saturated { in_flight: 1 });
    drop(held);
    assert_eq!(limiter.in_flight(), 0);
    let admitted = limiter.admit(&topic_key("check-runs")).await.unwrap();
    assert!(matches!(admitted, RefreshAdmission::Granted(_)), "the released permit was not reused");
}

#[tokio::test]
async fn distinct_topics_hold_independent_intervals() {
    let clock = TestClock::new();
    let limiter = limiter(MAX_REFRESH_CONCURRENCY, Arc::clone(&clock));
    let topics = ["pull-requests", "check-runs", "reviews", "issues"];
    assert!(topics.len() >= 4, "topic population is {}", topics.len());
    let mut refused = Vec::new();
    for topic in topics {
        match limiter.admit(&topic_key(topic)).await.unwrap() {
            RefreshAdmission::Granted(lease) => drop(lease),
            RefreshAdmission::Refused(_) => refused.push(topic),
        }
    }
    assert!(refused.is_empty(), "independent topics refused: {refused:?}");
    let mut repeats = Vec::new();
    for topic in topics {
        if matches!(limiter.admit(&topic_key(topic)).await.unwrap(), RefreshAdmission::Granted(_)) {
            repeats.push(topic);
        }
    }
    assert!(repeats.is_empty(), "topics admitted twice inside the interval: {repeats:?}");
}

#[test]
fn limiter_bounds_are_validated() {
    let clock = TestClock::new() as Arc<dyn Clock>;
    let refused = [
        RefreshLimiter::new(0, Duration::from_secs(INTERVAL_SECONDS), Arc::clone(&clock)),
        RefreshLimiter::new(
            MAX_REFRESH_CONCURRENCY + 1,
            Duration::from_secs(INTERVAL_SECONDS),
            Arc::clone(&clock),
        ),
        RefreshLimiter::new(
            1,
            Duration::from_secs(MIN_REFRESH_INTERVAL_SECONDS - 1),
            Arc::clone(&clock),
        ),
        RefreshLimiter::new(
            1,
            Duration::from_secs(MAX_REFRESH_INTERVAL_SECONDS + 1),
            Arc::clone(&clock),
        ),
        RefreshLimiter::new(1, Duration::from_millis(60_500), Arc::clone(&clock)),
    ];
    assert!(refused.len() >= 5, "limiter rejection population is {}", refused.len());
    let accepted: Vec<usize> = refused
        .iter()
        .enumerate()
        .filter(|(_, outcome)| outcome.is_ok())
        .map(|(index, _)| index)
        .collect();
    assert!(accepted.is_empty(), "out-of-range limiters accepted at {accepted:?}");
    assert!(RefreshLimiter::new(
        MAX_REFRESH_CONCURRENCY,
        Duration::from_secs(MIN_REFRESH_INTERVAL_SECONDS),
        Arc::clone(&clock),
    )
    .is_ok());
}

#[tokio::test]
async fn an_awaited_admission_still_honours_the_interval() {
    let clock = TestClock::new();
    let limiter = limiter(1, Arc::clone(&clock));
    let key = topic_key("pull-requests");
    let first = limiter.admit(&key).await.unwrap();
    assert!(matches!(first, RefreshAdmission::Granted(_)), "the first refresh must be admitted");
    drop(first);
    let second = limiter.admit(&key).await.unwrap();
    let RefreshAdmission::Refused(reason) = second else {
        panic!("expected a refusal inside the interval");
    };
    assert_eq!(reason, RefreshRefusal::TooSoon { retry_in_seconds: INTERVAL_SECONDS });
    assert_eq!(limiter.in_flight(), 0);
}
