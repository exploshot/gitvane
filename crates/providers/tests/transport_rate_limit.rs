use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::contract::time::Timestamp;
use providers::transport::origin::InstanceOrigin;
use providers::transport::rate_limit::{
    MAX_RETRY_AFTER_SECONDS, MAX_TRACKED_RATE_LIMIT_ACCOUNTS, MIN_RATE_LIMIT_COOLOFF_SECONDS,
    RateLimitHeaderFault, RateLimitLedger, RateLimitStatus, RateLimitVerdict, RetryAdvice,
    cool_off_seconds, retry_advice,
};
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use shared_errors::{Error, RateLimitKind};

const NOW_SECONDS: i64 = 1_700_000_000;
const RETRY_AFTER_DATE: &str = "Tue, 14 Nov 2023 22:15:20 GMT";
const RETRY_AFTER_DATE_WAIT_SECONDS: u64 = 120;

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

fn cool_off(probe: &HeaderMap) -> u64 {
    cool_off_seconds(probe, &now(), &mut Vec::new()).unwrap()
}

fn assert_distinct_inputs(labels: &[&str]) {
    let mut seen: Vec<&str> = labels.to_vec();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), labels.len(), "the probe population repeats an input");
    assert!(!seen.is_empty(), "the probe population is empty");
}

fn advice_class(advice: RetryAdvice) -> usize {
    match advice {
        RetryAdvice::Absent => 0,
        RetryAdvice::Rejected => 1,
        RetryAdvice::Wait { clamped: false, .. } => 2,
        RetryAdvice::Wait { clamped: true, .. } => 3,
    }
}

fn assert_covers_classes(classes: &[usize], expected: &[usize]) {
    for class in expected {
        assert!(classes.contains(class), "the population never exercises advice class {class}");
    }
}

#[test]
fn a_hostile_retry_after_header_is_rejected_or_clamped() {
    let cases: [(&str, RetryAdvice); 8] = [
        ("", RetryAdvice::Rejected),
        ("   ", RetryAdvice::Rejected),
        ("-1", RetryAdvice::Rejected),
        ("-999999999999999999999", RetryAdvice::Rejected),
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
    let labels: Vec<&str> = cases.iter().map(|(raw, _)| *raw).collect();
    assert_distinct_inputs(&labels);
    let classes: Vec<usize> = cases.iter().map(|(_, want)| advice_class(*want)).collect();
    assert_covers_classes(&classes, &[1, 2, 3]);
    let mut evaluated = 0;
    for (raw, want) in cases {
        let advice = retry_advice(&headers(&[("retry-after", raw)]), &now()).unwrap();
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
    let labels: Vec<&str> = cases.iter().map(|(raw, _)| *raw).collect();
    assert_distinct_inputs(&labels);
    let mut waits: Vec<u64> = cases.iter().map(|(_, want)| *want).collect();
    waits.sort_unstable();
    waits.dedup();
    assert_eq!(waits.len(), cases.len(), "the accepted header population repeats a wait");
    for (raw, want) in cases {
        let advice = retry_advice(&headers(&[("retry-after", raw)]), &now()).unwrap();
        assert_eq!(advice, RetryAdvice::Wait { seconds: want, clamped: false }, "{raw:?}");
        assert_eq!(advice.seconds(), Some(want));
        assert_ne!(advice, RetryAdvice::Rejected);
    }
}

#[test]
fn an_http_date_retry_after_sets_the_cool_off() {
    let dated = headers(&[("retry-after", RETRY_AFTER_DATE)]);
    assert_eq!(
        retry_advice(&dated, &now()).unwrap(),
        RetryAdvice::Wait { seconds: RETRY_AFTER_DATE_WAIT_SECONDS, clamped: false }
    );
    assert_eq!(cool_off(&dated), RETRY_AFTER_DATE_WAIT_SECONDS);
    let ledger = RateLimitLedger::new().unwrap();
    let verdict =
        ledger.observe(&scope("dated"), StatusCode::TOO_MANY_REQUESTS, &dated, &now()).unwrap();
    assert!(matches!(
        verdict.status,
        RateLimitStatus::Limited {
            retry_in_seconds: RETRY_AFTER_DATE_WAIT_SECONDS,
            clamped: false,
            ..
        }
    ));
}

#[test]
fn past_and_distant_http_dates_are_bounded() {
    let past = headers(&[("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT")]);
    assert_eq!(
        retry_advice(&past, &now()).unwrap(),
        RetryAdvice::Wait { seconds: 0, clamped: false }
    );
    assert_eq!(cool_off(&past), MIN_RATE_LIMIT_COOLOFF_SECONDS);
    let distant = headers(&[("retry-after", "Tue, 14 Nov 2023 22:23:20 GMT")]);
    assert_eq!(
        retry_advice(&distant, &now()).unwrap(),
        RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true }
    );
}

#[test]
fn an_absent_retry_after_header_is_absent() {
    let advice = retry_advice(&HeaderMap::new(), &now()).unwrap();
    assert_eq!(advice, RetryAdvice::Absent);
    assert_eq!(advice.seconds(), None);
    assert_eq!(advice_class(advice), 0);
}

#[test]
fn a_forged_retry_advice_is_clamped_when_read() {
    let forged = RetryAdvice::Wait { seconds: u64::MAX, clamped: false };
    assert_eq!(forged.seconds(), Some(MAX_RETRY_AFTER_SECONDS));
}

#[test]
fn the_cool_off_never_exceeds_the_retry_after_ceiling() {
    let reset_soon = (NOW_SECONDS + 30).to_string();
    let probes: Vec<(&str, HeaderMap)> = vec![
        ("retry-after far future", headers(&[("retry-after", "999999999")])),
        ("reset far future", headers(&[("x-ratelimit-reset", "99999999999999999")])),
        ("reset at the epoch", headers(&[("x-ratelimit-reset", "0")])),
        ("reset within the floor", headers(&[("ratelimit-reset", &reset_soon)])),
        ("no advice at all", HeaderMap::new()),
    ];
    let labels: Vec<&str> = probes.iter().map(|(label, _)| *label).collect();
    assert_distinct_inputs(&labels);
    let breaches: Vec<&str> = probes
        .iter()
        .filter(|(_, probe)| cool_off(probe) > MAX_RETRY_AFTER_SECONDS)
        .map(|(label, _)| *label)
        .collect();
    assert!(breaches.is_empty(), "unbounded cool-off at {breaches:?}");
    let floored: Vec<&str> = probes
        .iter()
        .filter(|(_, probe)| cool_off(probe) == MIN_RATE_LIMIT_COOLOFF_SECONDS)
        .map(|(label, _)| *label)
        .collect();
    assert!(
        floored.contains(&"reset within the floor") && floored.contains(&"no advice at all"),
        "the default cool-off was not applied: {floored:?}"
    );
}

#[test]
fn a_reset_header_in_the_past_falls_back_to_the_default_cool_off() {
    let stale = headers(&[("x-ratelimit-reset", &(NOW_SECONDS - 600).to_string())]);
    assert_eq!(cool_off(&stale), MIN_RATE_LIMIT_COOLOFF_SECONDS);
}

#[test]
fn a_malformed_rate_limit_reset_header_is_recorded_and_still_cools_off() {
    let malformed = headers(&[("x-ratelimit-reset", "not-a-number")]);
    let mut faults = Vec::new();
    assert_eq!(
        cool_off_seconds(&malformed, &now(), &mut faults).unwrap(),
        MIN_RATE_LIMIT_COOLOFF_SECONDS
    );
    assert_eq!(faults, vec![RateLimitHeaderFault::Reset]);
}

#[test]
fn malformed_retry_after_dates_propagate_through_rate_limit_observation() {
    let malformed = headers(&[("retry-after", "not-a-date")]);
    let advice = retry_advice(&malformed, &now());
    assert!(
        matches!(advice, Err(Error::Validation { reason }) if reason == "provider retry-after date is malformed")
    );

    let ledger = RateLimitLedger::new().unwrap();
    let result =
        ledger.observe(&scope("malformed-date"), StatusCode::TOO_MANY_REQUESTS, &malformed, &now());
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == "provider retry-after date is malformed")
    );
}

#[test]
fn a_malformed_reset_on_a_rate_limited_response_still_applies_the_default_cool_off() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("42");
    let verdict = ledger
        .observe(
            &account,
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("x-ratelimit-reset", "not-a-number")]),
            &now(),
        )
        .unwrap();
    assert_eq!(
        verdict,
        RateLimitVerdict {
            status: RateLimitStatus::Limited {
                until: at(MIN_RATE_LIMIT_COOLOFF_SECONDS as i64),
                retry_in_seconds: MIN_RATE_LIMIT_COOLOFF_SECONDS,
                clamped: false,
                kind: RateLimitKind::Primary,
            },
            header_faults: vec![RateLimitHeaderFault::Reset],
        }
    );
    assert_eq!(
        ledger.verdict(&account, &now()).unwrap().header_faults,
        vec![RateLimitHeaderFault::Reset]
    );
}

#[test]
fn every_malformed_rate_limit_header_is_reported_at_once() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("42");
    let verdict = ledger
        .observe(
            &account,
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[
                ("x-ratelimit-limit", "many"),
                ("x-ratelimit-remaining", "some"),
                ("x-ratelimit-reset", "soon"),
            ]),
            &now(),
        )
        .unwrap();
    let expected = vec![
        RateLimitHeaderFault::Limit,
        RateLimitHeaderFault::Remaining,
        RateLimitHeaderFault::Reset,
    ];
    let mut distinct = expected.clone();
    distinct.dedup();
    assert_eq!(distinct.len(), expected.len(), "the fault population repeats a header");
    assert_eq!(verdict.header_faults, expected);
    assert!(matches!(verdict.status, RateLimitStatus::Limited { .. }));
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
        RateLimitVerdict {
            status: RateLimitStatus::Limited {
                until: at(120),
                retry_in_seconds: 120,
                clamped: false,
                kind: RateLimitKind::Primary,
            },
            header_faults: Vec::new(),
        },
        "the cool-off was not recorded"
    );
    assert!(matches!(
        ledger.verdict(&account, &at(119)).unwrap().status,
        RateLimitStatus::Limited { .. }
    ));
    assert_eq!(
        ledger.verdict(&account, &at(120)).unwrap().status,
        RateLimitStatus::Available { remaining: Some(0) }
    );
    assert_eq!(
        ledger.verdict(&scope("43"), &now()).unwrap().status,
        RateLimitStatus::Available { remaining: None },
        "an unobserved account was tracked"
    );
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
        RateLimitVerdict {
            status: RateLimitStatus::Limited {
                until: at(200),
                retry_in_seconds: 190,
                clamped: false,
                kind: RateLimitKind::Primary,
            },
            header_faults: Vec::new(),
        },
        "a 200 wiped the in-force cool-off"
    );
    assert_eq!(
        ledger.verdict(&account, &at(200)).unwrap().status,
        RateLimitStatus::Available { remaining: Some(4999) },
        "the successful budget was not retained"
    );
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
        shortened.status,
        RateLimitStatus::Limited {
            until: at(300),
            retry_in_seconds: 290,
            clamped: false,
            kind: RateLimitKind::Primary
        }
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
        .observe(&account, StatusCode::OK, &headers(&[("x-ratelimit-remaining", "10")]), &at(61))
        .unwrap();
    assert_eq!(recovered.status, RateLimitStatus::Available { remaining: Some(10) });
    assert_eq!(
        ledger.verdict(&account, &at(61)).unwrap().status,
        RateLimitStatus::Available { remaining: Some(10) }
    );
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
    assert_eq!(plain.status, RateLimitStatus::Available { remaining: Some(12) });
    let budgeted = ledger
        .observe(
            &exhausted,
            StatusCode::FORBIDDEN,
            &headers(&[("x-ratelimit-remaining", "0")]),
            &now(),
        )
        .unwrap();
    assert_eq!(
        budgeted.status,
        RateLimitStatus::Limited {
            until: now().plus_seconds(MIN_RATE_LIMIT_COOLOFF_SECONDS).unwrap(),
            retry_in_seconds: MIN_RATE_LIMIT_COOLOFF_SECONDS,
            clamped: false,
            kind: RateLimitKind::Primary,
        }
    );
}

#[test]
fn conflicting_duplicate_remaining_headers_are_rejected() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("duplicate-remaining");
    let mut duplicated = headers(&[("x-ratelimit-remaining", "10")]);
    duplicated
        .append(HeaderName::from_static("x-ratelimit-remaining"), HeaderValue::from_static("0"));
    let verdict = ledger.observe(&account, StatusCode::FORBIDDEN, &duplicated, &now()).unwrap();
    assert_eq!(verdict.header_faults, vec![RateLimitHeaderFault::Remaining]);
    assert_eq!(verdict.status, RateLimitStatus::Available { remaining: None });
}

#[test]
fn conflicting_remaining_header_aliases_do_not_cool_off_a_forbidden_account() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("conflicting-aliases");
    let conflicted = headers(&[("x-ratelimit-remaining", "10"), ("ratelimit-remaining", "0")]);

    let verdict = ledger.observe(&account, StatusCode::FORBIDDEN, &conflicted, &now()).unwrap();

    assert_eq!(verdict.header_faults, vec![RateLimitHeaderFault::Remaining]);
    assert_eq!(verdict.status, RateLimitStatus::Available { remaining: None });
}

#[test]
fn a_search_budget_cool_off_does_not_refuse_core() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("separate-buckets");
    let search = headers(&[("x-ratelimit-resource", "search"), ("x-ratelimit-remaining", "0")]);
    let limited = ledger.observe(&account, StatusCode::FORBIDDEN, &search, &now()).unwrap();
    assert!(matches!(limited.status, RateLimitStatus::Limited { .. }));
    assert!(matches!(
        ledger.verdict_for(&account, "search", &now()).unwrap().status,
        RateLimitStatus::Limited { .. }
    ));
    assert_eq!(
        ledger.verdict_for(&account, "core", &now()).unwrap().status,
        RateLimitStatus::Available { remaining: None }
    );
    let core = ledger
        .observe(
            &account,
            StatusCode::OK,
            &headers(&[("x-ratelimit-resource", "core"), ("x-ratelimit-remaining", "4999")]),
            &now(),
        )
        .unwrap();
    assert_eq!(core.status, RateLimitStatus::Available { remaining: Some(4999) });
}

#[test]
fn malformed_remaining_on_forbidden_is_only_a_header_fault() {
    let ledger = RateLimitLedger::new().unwrap();
    let account = scope("malformed-forbidden");
    let verdict = ledger
        .observe(
            &account,
            StatusCode::FORBIDDEN,
            &headers(&[("x-ratelimit-remaining", "invalid")]),
            &now(),
        )
        .unwrap();
    assert_eq!(verdict.header_faults, vec![RateLimitHeaderFault::Remaining]);
    assert_eq!(verdict.status, RateLimitStatus::Available { remaining: None });
    assert_eq!(ledger.verdict(&account, &now()).unwrap().status, verdict.status);
}

fn remaining_for(ledger: &RateLimitLedger, account: &str) -> Option<u64> {
    match ledger.verdict(&scope(account), &now()).unwrap().status {
        RateLimitStatus::Available { remaining } => remaining,
        RateLimitStatus::Limited { .. } => None,
    }
}

fn seed_budget(ledger: &RateLimitLedger, index: usize) {
    ledger
        .observe(
            &scope(&index.to_string()),
            StatusCode::OK,
            &headers(&[("x-ratelimit-remaining", &(index + 1).to_string())]),
            &now(),
        )
        .unwrap();
}

#[test]
fn accounts_beyond_the_tracked_ceiling_are_evicted_rather_than_grown() {
    let ledger = RateLimitLedger::new().unwrap();
    let overflow = MAX_TRACKED_RATE_LIMIT_ACCOUNTS + 8;
    assert!(overflow > MAX_TRACKED_RATE_LIMIT_ACCOUNTS, "the probe population cannot overflow");
    for index in 0..overflow {
        seed_budget(&ledger, index);
    }
    let retained: Vec<usize> = (0..overflow)
        .filter(|index| remaining_for(&ledger, &index.to_string()) == Some(*index as u64 + 1))
        .collect();
    assert_eq!(
        retained.len(),
        MAX_TRACKED_RATE_LIMIT_ACCOUNTS,
        "the ledger grew past its ceiling: {retained:?}"
    );
    assert_eq!(remaining_for(&ledger, "0"), None, "the oldest account was not evicted");
    assert_eq!(
        remaining_for(&ledger, &(overflow - 1).to_string()),
        Some(overflow as u64),
        "the newest account was not tracked"
    );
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
        RateLimitVerdict {
            status: RateLimitStatus::Available { remaining: None },
            header_faults: Vec::new(),
        }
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
        seed_budget(&ledger, index);
    }
    let expired: Vec<usize> = (1..MAX_TRACKED_RATE_LIMIT_ACCOUNTS)
        .filter(|index| remaining_for(&ledger, &index.to_string()) == Some(*index as u64 + 1))
        .collect();
    assert_eq!(
        expired.len(),
        MAX_TRACKED_RATE_LIMIT_ACCOUNTS - 1,
        "the expired population is not the ledger ceiling less the limited account"
    );
    seed_budget(&ledger, MAX_TRACKED_RATE_LIMIT_ACCOUNTS);
    assert!(
        matches!(
            ledger.verdict(&scope("0"), &now()).unwrap().status,
            RateLimitStatus::Limited { .. }
        ),
        "the in-force cool-off was evicted instead of an expired entry"
    );
    assert_eq!(
        remaining_for(&ledger, "1"),
        None,
        "the oldest expired entry should have been evicted first"
    );
}

#[test]
fn a_full_ledger_of_active_cooldowns_refuses_new_accounts() {
    let ledger = RateLimitLedger::new().unwrap();
    let accounts: Vec<usize> = (0..MAX_TRACKED_RATE_LIMIT_ACCOUNTS).collect();
    assert!(accounts.len() >= 2, "the cooldown population is too small");
    for index in &accounts {
        ledger
            .observe(
                &scope(&index.to_string()),
                StatusCode::TOO_MANY_REQUESTS,
                &headers(&[("retry-after", "300")]),
                &now(),
            )
            .unwrap();
    }
    let active: Vec<usize> = accounts
        .iter()
        .filter(|index| {
            matches!(
                ledger.verdict(&scope(&index.to_string()), &now()).unwrap().status,
                RateLimitStatus::Limited { .. }
            )
        })
        .copied()
        .collect();
    assert!(active.len() >= 2, "the active cooldown population is too small");
    assert_eq!(active.len(), accounts.len());
    assert!(matches!(
        ledger.observe(
            &scope("overflow"),
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "300")]),
            &now(),
        ),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        ledger.verdict(&scope("0"), &now()).unwrap().status,
        RateLimitStatus::Limited { .. }
    ));
}

#[test]
fn longest_retry_reports_the_largest_active_cooldown_across_accounts() {
    let ledger = RateLimitLedger::new().unwrap();
    assert_eq!(ledger.longest_retry_in_seconds(&now()).unwrap(), None);
    let waits = [("short", "60"), ("long", "120"), ("middle", "90")];
    assert!(waits.len() >= 3, "the cooldown population is too small");
    for (account, wait) in waits {
        ledger
            .observe(
                &scope(account),
                StatusCode::TOO_MANY_REQUESTS,
                &headers(&[("retry-after", wait)]),
                &now(),
            )
            .unwrap();
    }
    assert_eq!(ledger.longest_retry_in_seconds(&now()).unwrap(), Some(120));
    assert_eq!(ledger.longest_retry_in_seconds(&at(100)).unwrap(), Some(20));
    assert_eq!(ledger.longest_retry_in_seconds(&at(120)).unwrap(), None);
}

#[test]
fn longest_retry_is_bounded_by_the_retry_after_ceiling() {
    let ledger = RateLimitLedger::new().unwrap();
    ledger
        .observe(
            &scope("capped"),
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "86400")]),
            &now(),
        )
        .unwrap();
    assert_eq!(ledger.longest_retry_in_seconds(&now()).unwrap(), Some(MAX_RETRY_AFTER_SECONDS));
}
