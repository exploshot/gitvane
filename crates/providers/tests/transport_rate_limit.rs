use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::contract::time::Timestamp;
use providers::transport::origin::InstanceOrigin;
use providers::transport::rate_limit::{
    cool_off_seconds, retry_advice, RateLimitLedger, RateLimitVerdict, RetryAdvice, RetryRejection,
    DEFAULT_RATE_LIMIT_COOLOFF_SECONDS, MAX_RETRY_AFTER_SECONDS, MAX_TRACKED_RATE_LIMIT_ACCOUNTS,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::StatusCode;

const NOW_SECONDS: i64 = 1_700_000_000;

fn now() -> Timestamp {
    Timestamp::from_epoch_seconds(NOW_SECONDS).unwrap()
}

fn at(offset: i64) -> Timestamp {
    Timestamp::from_epoch_seconds(NOW_SECONDS + offset).unwrap()
}

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    map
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

#[test]
fn a_hostile_retry_after_header_is_rejected_or_clamped() {
    let cases: [(&str, RetryAdvice); 12] = [
        ("", RetryAdvice::Rejected { reason: RetryRejection::Empty }),
        ("   ", RetryAdvice::Rejected { reason: RetryRejection::Empty }),
        ("-1", RetryAdvice::Rejected { reason: RetryRejection::Negative }),
        ("-999999999999999999999", RetryAdvice::Rejected { reason: RetryRejection::Negative }),
        ("nan", RetryAdvice::Rejected { reason: RetryRejection::NotNumeric }),
        (
            "Wed, 21 Oct 2015 07:28:00 GMT",
            RetryAdvice::Rejected { reason: RetryRejection::NotNumeric },
        ),
        ("3.5", RetryAdvice::Rejected { reason: RetryRejection::NotNumeric }),
        ("1e9", RetryAdvice::Rejected { reason: RetryRejection::NotNumeric }),
        (
            "18446744073709551615",
            RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true },
        ),
        (
            "999999999999999999999999999999",
            RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true },
        ),
        ("301", RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true }),
        ("0", RetryAdvice::Wait { seconds: 0, clamped: false }),
    ];
    assert!(cases.len() >= 12, "hostile header population is {}", cases.len());
    let mut evaluated = 0;
    for (raw, want) in cases {
        let advice = retry_advice(&headers(&[("retry-after", raw)]));
        assert_eq!(advice, want, "retry-after {raw:?}");
        if let Some(seconds) = advice.seconds() {
            assert!(seconds <= MAX_RETRY_AFTER_SECONDS, "retry-after {raw:?} yielded {seconds}");
        }
        evaluated += 1;
    }
    assert_eq!(evaluated, cases.len());
}

#[test]
fn a_well_formed_retry_after_header_is_honoured_verbatim() {
    let cases = [("1", 1_u64), ("42", 42), ("  60  ", 60), ("300", MAX_RETRY_AFTER_SECONDS)];
    assert!(cases.len() >= 4, "accepted header population is {}", cases.len());
    for (raw, want) in cases {
        let advice = retry_advice(&headers(&[("retry-after", raw)]));
        assert_eq!(advice, RetryAdvice::Wait { seconds: want, clamped: false }, "{raw:?}");
        assert_eq!(advice.seconds(), Some(want));
        assert!(!matches!(advice, RetryAdvice::Rejected { .. }));
    }
}

#[test]
fn an_absent_retry_after_header_is_absent() {
    let advice = retry_advice(&HeaderMap::new());
    assert_eq!(advice, RetryAdvice::Absent);
    assert_eq!(advice.seconds(), None);
}

#[test]
fn a_forged_retry_advice_is_clamped_when_read() {
    let forged = RetryAdvice::Wait { seconds: u64::MAX, clamped: false };
    assert_eq!(forged.seconds(), Some(MAX_RETRY_AFTER_SECONDS));
}

#[test]
fn the_cool_off_never_exceeds_the_retry_after_ceiling() {
    let probes = [
        headers(&[("retry-after", "999999999")]),
        headers(&[("x-ratelimit-reset", "99999999999999999")]),
        headers(&[("x-ratelimit-reset", "0")]),
        headers(&[("ratelimit-reset", &(NOW_SECONDS + 30).to_string())]),
        HeaderMap::new(),
    ];
    assert!(probes.len() >= 5, "cool-off probe population is {}", probes.len());
    let breaches: Vec<usize> = probes
        .iter()
        .enumerate()
        .filter(|(_, probe)| cool_off_seconds(probe, &now()).unwrap() > MAX_RETRY_AFTER_SECONDS)
        .map(|(index, _)| index)
        .collect();
    assert!(breaches.is_empty(), "unbounded cool-off at probe {breaches:?}");
    assert_eq!(cool_off_seconds(&probes[3], &now()).unwrap(), DEFAULT_RATE_LIMIT_COOLOFF_SECONDS);
    assert_eq!(cool_off_seconds(&probes[4], &now()).unwrap(), DEFAULT_RATE_LIMIT_COOLOFF_SECONDS);
}

#[test]
fn a_reset_header_in_the_past_falls_back_to_the_default_cool_off() {
    let stale = headers(&[("x-ratelimit-reset", &(NOW_SECONDS - 600).to_string())]);
    assert_eq!(cool_off_seconds(&stale, &now()).unwrap(), DEFAULT_RATE_LIMIT_COOLOFF_SECONDS);
}

#[test]
fn a_malformed_rate_limit_reset_header_is_a_typed_error_not_no_limit() {
    let malformed = headers(&[("x-ratelimit-reset", "not-a-number")]);
    assert!(cool_off_seconds(&malformed, &now()).is_err());
}

#[test]
fn a_rate_limited_response_records_a_bounded_cool_off() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("42");
    let verdict = ledger
        .observe(
            &account,
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "120"), ("x-ratelimit-remaining", "0")]),
            &now(),
        )
        .unwrap();
    assert_eq!(
        verdict,
        RateLimitVerdict::Limited { until: at(120), retry_in_seconds: 120, clamped: false },
        "the cool-off was not recorded"
    );
    assert!(matches!(
        ledger.verdict(&account, &at(119)).unwrap(),
        RateLimitVerdict::Limited { .. }
    ));
    assert!(matches!(
        ledger.verdict(&account, &at(120)).unwrap(),
        RateLimitVerdict::Available { .. }
    ));
    assert_eq!(ledger.tracked().unwrap(), 1);
}

#[test]
fn a_successful_response_cannot_clear_an_in_force_cool_off() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("42");
    ledger
        .observe(
            &account,
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "200")]),
            &now(),
        )
        .unwrap();
    let after_success = ledger
        .observe(
            &account,
            StatusCode::OK,
            &headers(&[("x-ratelimit-limit", "5000"), ("x-ratelimit-remaining", "4999")]),
            &at(10),
        )
        .unwrap();
    assert_eq!(
        after_success,
        RateLimitVerdict::Limited { until: at(200), retry_in_seconds: 190, clamped: false },
        "a 200 wiped the in-force cool-off"
    );
    let state = ledger.state(&account).unwrap().expect("the account must be tracked");
    assert_eq!(state.limit(), Some(5000));
    assert_eq!(state.remaining(), Some(4999));
    assert_eq!(state.limited_until(), Some(&at(200)));
}

#[test]
fn a_later_rate_limit_cannot_shorten_an_in_force_cool_off() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("42");
    ledger
        .observe(
            &account,
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "300")]),
            &now(),
        )
        .unwrap();
    let shortened = ledger
        .observe(
            &account,
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "1")]),
            &at(10),
        )
        .unwrap();
    assert_eq!(
        shortened,
        RateLimitVerdict::Limited { until: at(300), retry_in_seconds: 290, clamped: false }
    );
}

#[test]
fn an_expired_cool_off_stops_limiting() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("42");
    ledger
        .observe(
            &account,
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "30")]),
            &now(),
        )
        .unwrap();
    let recovered = ledger
        .observe(&account, StatusCode::OK, &headers(&[("x-ratelimit-remaining", "10")]), &at(31))
        .unwrap();
    assert_eq!(recovered, RateLimitVerdict::Available { remaining: Some(10) });
    assert!(matches!(
        ledger.verdict(&account, &at(31)).unwrap(),
        RateLimitVerdict::Available { .. }
    ));
}

#[test]
fn a_forbidden_response_only_rate_limits_when_the_budget_is_exhausted() {
    let ledger = RateLimitLedger::new().unwrap();
    let denied = scope("1");
    let exhausted = scope("2");
    let plain = ledger
        .observe(
            &denied,
            StatusCode::FORBIDDEN,
            &headers(&[("x-ratelimit-remaining", "12")]),
            &now(),
        )
        .unwrap();
    assert_eq!(plain, RateLimitVerdict::Available { remaining: Some(12) });
    let budgeted = ledger
        .observe(
            &exhausted,
            StatusCode::FORBIDDEN,
            &headers(&[("x-ratelimit-remaining", "0")]),
            &now(),
        )
        .unwrap();
    assert_eq!(
        budgeted,
        RateLimitVerdict::Limited {
            until: now().plus_seconds(DEFAULT_RATE_LIMIT_COOLOFF_SECONDS).unwrap(),
            retry_in_seconds: DEFAULT_RATE_LIMIT_COOLOFF_SECONDS,
            clamped: false,
        }
    );
}

#[test]
fn accounts_beyond_the_tracked_ceiling_are_evicted_rather_than_grown() {
    let ledger = RateLimitLedger::new().unwrap();
    let overflow = MAX_TRACKED_RATE_LIMIT_ACCOUNTS + 8;
    for index in 0..overflow {
        ledger
            .observe(&scope(&index.to_string()), StatusCode::OK, &HeaderMap::new(), &now())
            .unwrap();
    }
    assert!(overflow > MAX_TRACKED_RATE_LIMIT_ACCOUNTS);
    assert_eq!(ledger.tracked().unwrap(), MAX_TRACKED_RATE_LIMIT_ACCOUNTS);
    assert!(ledger.state(&scope("0")).unwrap().is_none());
    assert!(ledger.state(&scope(&(overflow - 1).to_string())).unwrap().is_some());
}

#[test]
fn an_oversized_ledger_capacity_is_refused() {
    assert!(RateLimitLedger::with_capacity(MAX_TRACKED_RATE_LIMIT_ACCOUNTS + 1).is_err());
    assert!(RateLimitLedger::with_capacity(0).is_err());
    assert!(RateLimitLedger::with_capacity(MAX_TRACKED_RATE_LIMIT_ACCOUNTS).is_ok());
}

#[test]
fn an_untracked_account_is_available() {
    let ledger = RateLimitLedger::new().unwrap();
    assert_eq!(
        ledger.verdict(&scope("unseen"), &now()).unwrap(),
        RateLimitVerdict::Available { remaining: None }
    );
}

#[test]
fn eviction_prefers_an_expired_entry_over_an_in_force_cool_off() {
    let ledger = RateLimitLedger::new().unwrap();
    ledger
        .observe(
            &scope("0"),
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "300")]),
            &now(),
        )
        .unwrap();
    for index in 1..MAX_TRACKED_RATE_LIMIT_ACCOUNTS {
        ledger
            .observe(&scope(&index.to_string()), StatusCode::OK, &HeaderMap::new(), &now())
            .unwrap();
    }
    assert_eq!(ledger.tracked().unwrap(), MAX_TRACKED_RATE_LIMIT_ACCOUNTS);
    ledger.observe(&scope("overflow"), StatusCode::OK, &HeaderMap::new(), &now()).unwrap();
    assert_eq!(ledger.tracked().unwrap(), MAX_TRACKED_RATE_LIMIT_ACCOUNTS);
    assert!(
        matches!(ledger.verdict(&scope("0"), &now()).unwrap(), RateLimitVerdict::Limited { .. }),
        "the in-force cool-off was evicted instead of an expired entry"
    );
    assert!(
        ledger.state(&scope("1")).unwrap().is_none(),
        "the oldest expired entry should have been evicted first"
    );
}
