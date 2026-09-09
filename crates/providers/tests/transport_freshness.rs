use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use providers::contract::time::{Clock, Timestamp};
use providers::transport::freshness::{
    CachedResponse, FetchOutcome, Freshness, FreshnessContext, FreshnessState, StaleAfter,
    DEFAULT_STALE_AFTER_SECONDS, MAX_STALE_AFTER_SECONDS,
};
use shared_errors::Result;

const NOW_SECONDS: i64 = 1_700_000_000;
const PAYLOAD: &str = "provider-payload";

struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

fn at(offset: i64) -> Timestamp {
    Timestamp::from_epoch_seconds(NOW_SECONDS + offset).unwrap()
}

#[test]
fn a_freshly_fetched_entry_is_fresh_only_inside_its_horizon() {
    let horizon = StaleAfter::default();
    let freshness = Freshness::fetched(at(0));
    let inside = [0, 1, DEFAULT_STALE_AFTER_SECONDS - 1, DEFAULT_STALE_AFTER_SECONDS];
    let outside =
        [DEFAULT_STALE_AFTER_SECONDS + 1, DEFAULT_STALE_AFTER_SECONDS * 2, MAX_STALE_AFTER_SECONDS];
    assert!(inside.len() >= 4, "in-horizon population is {}", inside.len());
    assert!(outside.len() >= 3, "out-of-horizon population is {}", outside.len());
    let leaked: Vec<i64> = outside
        .into_iter()
        .filter(|offset| freshness.state_at(&at(*offset), horizon) != FreshnessState::Stale)
        .collect();
    assert!(leaked.is_empty(), "stale ages reported as fresh at {leaked:?}");
    for offset in inside {
        assert_eq!(freshness.state_at(&at(offset), horizon), FreshnessState::Fresh, "at {offset}");
    }
}

#[test]
fn a_revalidated_entry_reports_revalidated_and_restarts_its_horizon() {
    let horizon = StaleAfter::default();
    let fetched = Freshness::fetched(at(0));
    let revalidated = fetched.revalidated(at(DEFAULT_STALE_AFTER_SECONDS));
    assert_eq!(revalidated.fetched_at(), &at(0));
    assert_eq!(revalidated.checked_at(), &at(DEFAULT_STALE_AFTER_SECONDS));
    assert_eq!(
        revalidated.state_at(&at(DEFAULT_STALE_AFTER_SECONDS), horizon),
        FreshnessState::Revalidated
    );
    assert_eq!(
        revalidated.state_at(&at(DEFAULT_STALE_AFTER_SECONDS * 2), horizon),
        FreshnessState::Revalidated
    );
    assert_eq!(
        revalidated.state_at(&at(DEFAULT_STALE_AFTER_SECONDS * 2 + 1), horizon),
        FreshnessState::Stale
    );
    assert!(fetched.is_stale_at(&at(DEFAULT_STALE_AFTER_SECONDS + 1), horizon));
}

#[test]
fn an_entry_stamped_in_the_future_is_stale_rather_than_fresh() {
    let horizon = StaleAfter::default();
    let freshness = Freshness::fetched(at(600));
    let skews = [-1, -60, -600, -DEFAULT_STALE_AFTER_SECONDS];
    assert!(skews.len() >= 4, "skew population is {}", skews.len());
    let trusted: Vec<i64> = skews
        .into_iter()
        .filter(|skew| freshness.state_at(&at(600 + skew), horizon) != FreshnessState::Stale)
        .collect();
    assert!(trusted.is_empty(), "future-stamped entries trusted at skews {trusted:?}");
    assert!(freshness.age_seconds(&at(0)) < 0);
}

#[test]
fn a_stale_cached_response_yields_no_fresh_value() {
    let horizon = StaleAfter::default();
    let cached = CachedResponse::new(PAYLOAD.to_owned(), at(0));
    assert_eq!(cached.fresh_value(&at(0), horizon).map(String::as_str), Some(PAYLOAD));
    assert_eq!(cached.fresh_value(&at(DEFAULT_STALE_AFTER_SECONDS + 1), horizon), None);
    assert_eq!(cached.stale_value().as_str(), PAYLOAD);
    assert_eq!(
        cached.state_at(&at(DEFAULT_STALE_AFTER_SECONDS + 1), horizon),
        FreshnessState::Stale
    );
}

#[test]
fn a_rate_limited_refresh_does_not_renew_the_horizon() {
    let horizon = StaleAfter::default();
    let cached = CachedResponse::new(PAYLOAD.to_owned(), at(0));
    let blocked = cached.apply(FetchOutcome::RateLimited { until: at(400), retry_in_seconds: 100 });
    assert_eq!(blocked.freshness().checked_at(), &at(0));
    assert_eq!(
        blocked.state_at(&at(DEFAULT_STALE_AFTER_SECONDS + 1), horizon),
        FreshnessState::Stale
    );
    assert_eq!(blocked.stale_value().as_str(), PAYLOAD);
}

#[test]
fn an_unchanged_refresh_renews_the_horizon_without_replacing_the_value() {
    let horizon = StaleAfter::default();
    let cached = CachedResponse::new(PAYLOAD.to_owned(), at(0));
    let renewed = cached.apply(FetchOutcome::Unchanged { checked_at: at(280) });
    assert_eq!(renewed.stale_value().as_str(), PAYLOAD);
    assert_eq!(renewed.freshness().fetched_at(), &at(0));
    assert_eq!(renewed.state_at(&at(280), horizon), FreshnessState::Revalidated);
    assert_eq!(renewed.fresh_value(&at(500), horizon).map(String::as_str), Some(PAYLOAD));
}

#[test]
fn a_fetched_refresh_replaces_the_value_and_the_horizon() {
    let horizon = StaleAfter::default();
    let cached = CachedResponse::new(PAYLOAD.to_owned(), at(0));
    let replaced =
        cached.apply(FetchOutcome::Fetched { value: "next".to_owned(), fetched_at: at(1_000) });
    assert_eq!(replaced.stale_value().as_str(), "next");
    assert_eq!(replaced.freshness().fetched_at(), &at(1_000));
    assert_eq!(replaced.state_at(&at(1_000), horizon), FreshnessState::Fresh);
}

#[test]
fn only_a_fetched_outcome_seeds_a_cache_entry() {
    let seeded: Vec<Option<CachedResponse<String>>> = vec![
        CachedResponse::adopt(FetchOutcome::Fetched {
            value: PAYLOAD.to_owned(),
            fetched_at: at(0),
        }),
        CachedResponse::adopt(FetchOutcome::Unchanged { checked_at: at(0) }),
        CachedResponse::adopt(FetchOutcome::RateLimited { until: at(60), retry_in_seconds: 60 }),
    ];
    assert!(seeded.len() >= 3, "adoption population is {}", seeded.len());
    let adopted: Vec<usize> = seeded
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.is_some())
        .map(|(index, _)| index)
        .collect();
    assert_eq!(adopted, vec![0]);
}

#[test]
fn outcome_predicates_partition_the_outcomes() {
    let fetched: FetchOutcome<String> =
        FetchOutcome::Fetched { value: PAYLOAD.to_owned(), fetched_at: at(0) };
    let unchanged: FetchOutcome<String> = FetchOutcome::Unchanged { checked_at: at(0) };
    let limited: FetchOutcome<String> =
        FetchOutcome::RateLimited { until: at(60), retry_in_seconds: 60 };
    assert_eq!(fetched.fetched().map(String::as_str), Some(PAYLOAD));
    assert!(!fetched.is_unchanged() && !fetched.is_rate_limited());
    assert!(unchanged.is_unchanged() && unchanged.fetched().is_none());
    assert!(limited.is_rate_limited() && limited.fetched().is_none());
}

#[test]
fn a_horizon_outside_its_supported_bounds_is_refused() {
    let refused =
        [StaleAfter::new(0), StaleAfter::new(-1), StaleAfter::new(MAX_STALE_AFTER_SECONDS + 1)];
    assert!(refused.len() >= 3, "horizon rejection population is {}", refused.len());
    let accepted: Vec<usize> = refused
        .iter()
        .enumerate()
        .filter(|(_, outcome)| outcome.is_ok())
        .map(|(index, _)| index)
        .collect();
    assert!(accepted.is_empty(), "out-of-range horizons accepted at {accepted:?}");
    assert_eq!(StaleAfter::new(1).unwrap().seconds(), 1);
    assert_eq!(
        StaleAfter::new(MAX_STALE_AFTER_SECONDS).unwrap().seconds(),
        MAX_STALE_AFTER_SECONDS
    );
    assert_eq!(StaleAfter::default().seconds(), DEFAULT_STALE_AFTER_SECONDS);
}

#[test]
fn the_context_reads_its_clock_and_carries_the_default_horizon() {
    let clock = Arc::new(TestClock(AtomicI64::new(NOW_SECONDS)));
    let context = FreshnessContext::new(Arc::clone(&clock) as Arc<dyn Clock>).unwrap();
    assert_eq!(context.now().unwrap(), at(0));
    assert_eq!(context.horizon().seconds(), DEFAULT_STALE_AFTER_SECONDS);
    clock.0.store(NOW_SECONDS + 42, Ordering::SeqCst);
    assert_eq!(context.now().unwrap(), at(42));
    assert_eq!(context.validators().len().unwrap(), 0);
    assert_eq!(context.rate_limits().tracked().unwrap(), 0);
}
