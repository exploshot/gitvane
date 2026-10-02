use std::sync::atomic::{AtomicI64, Ordering};

use providers::contract::time::{
    Clock, MAX_EPOCH_SECONDS, MIN_EPOCH_SECONDS, Timestamp, seconds_as_i64, seconds_as_u32,
};
use shared_errors::Result;

const FIELD: &str = "timestamp";

struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

fn sample_epochs() -> Vec<i64> {
    vec![
        MIN_EPOCH_SECONDS,
        1,
        59,
        60,
        86_399,
        86_400,
        68_169_600,
        951_782_400,
        1_078_012_800,
        1_700_000_000,
        4_102_444_800,
        MAX_EPOCH_SECONDS,
    ]
}

#[test]
fn every_epoch_second_round_trips_through_its_rendered_form() {
    let epochs = sample_epochs();
    assert!(epochs.len() >= 12, "epoch population is {}", epochs.len());
    let mismatched: Vec<i64> = epochs
        .iter()
        .copied()
        .filter(|epoch| match Timestamp::from_epoch_seconds(*epoch) {
            Ok(rendered) => match Timestamp::parse(rendered.as_str(), FIELD) {
                Ok(parsed) => parsed.epoch_seconds() != *epoch,
                Err(_) => true,
            },
            Err(_) => true,
        })
        .collect();
    assert!(mismatched.is_empty(), "epoch round-trip failed for {mismatched:?}");
}

#[test]
fn the_rendered_form_is_a_zulu_iso_timestamp() {
    let rendered = Timestamp::from_epoch_seconds(1_700_000_000).unwrap();
    assert_eq!(rendered.as_str(), "2023-11-14T22:13:20Z");
    assert_eq!(rendered.epoch_seconds(), 1_700_000_000);
    assert_eq!(Timestamp::from_epoch_seconds(0).unwrap().as_str(), "1970-01-01T00:00:00Z");
    assert_eq!(
        Timestamp::from_epoch_seconds(MAX_EPOCH_SECONDS).unwrap().as_str(),
        "9999-12-31T23:59:59Z"
    );
}

#[test]
fn an_epoch_second_outside_its_supported_bounds_is_refused() {
    let refused = [
        Timestamp::from_epoch_seconds(-1),
        Timestamp::from_epoch_seconds(i64::MIN),
        Timestamp::from_epoch_seconds(MAX_EPOCH_SECONDS + 1),
        Timestamp::from_epoch_seconds(i64::MAX),
    ];
    assert!(refused.len() >= 4, "out-of-range epoch population is {}", refused.len());
    let accepted: Vec<usize> = refused
        .iter()
        .enumerate()
        .filter(|(_, outcome)| outcome.is_ok())
        .map(|(index, _)| index)
        .collect();
    assert!(accepted.is_empty(), "out-of-range epochs accepted at {accepted:?}");
}

#[test]
fn parsed_timestamps_obey_the_epoch_bounds_after_their_offsets() {
    assert!(Timestamp::parse("1970-01-01T00:00:00+01:00", FIELD).is_err());
    assert!(Timestamp::parse("9999-12-31T23:59:59-00:01", FIELD).is_err());
    assert_eq!(
        Timestamp::parse("1970-01-01T01:00:00+01:00", FIELD).unwrap().epoch_seconds(),
        MIN_EPOCH_SECONDS
    );
    assert_eq!(
        Timestamp::parse("9999-12-31T22:59:59-01:00", FIELD).unwrap().epoch_seconds(),
        MAX_EPOCH_SECONDS
    );
}

#[test]
fn leap_seconds_must_match_a_recorded_utc_insertion() {
    assert!(Timestamp::parse("2026-10-02T12:00:60Z", FIELD).is_err());
    assert_eq!(
        Timestamp::parse("2016-12-31T23:59:60Z", FIELD).unwrap().epoch_seconds(),
        1_483_228_800
    );
}

#[test]
fn timestamp_offsets_require_exact_iso_shapes() {
    assert!(Timestamp::parse("2026-10-02T12:00:00+12:3:0", FIELD).is_err());
    assert!(Timestamp::parse("2026-10-02T12:00:00+12:30", FIELD).is_ok());
    assert!(Timestamp::parse("2026-10-02T12:00:00+1230", FIELD).is_err());
}

#[test]
fn adding_seconds_is_bounded_rather_than_wrapping() {
    let base = Timestamp::from_epoch_seconds(1_700_000_000).unwrap();
    assert_eq!(base.plus_seconds(0).unwrap(), base);
    assert_eq!(base.plus_seconds(300).unwrap().epoch_seconds(), 1_700_000_300);
    let overflows = [u64::MAX, u64::MAX / 2, i64::MAX as u64, MAX_EPOCH_SECONDS as u64];
    assert!(overflows.len() >= 4, "overflow population is {}", overflows.len());
    let accepted: Vec<u64> =
        overflows.into_iter().filter(|seconds| base.plus_seconds(*seconds).is_ok()).collect();
    assert!(accepted.is_empty(), "overflowing offsets accepted: {accepted:?}");
}

#[test]
fn elapsed_seconds_saturate_in_both_directions() {
    let earlier = Timestamp::from_epoch_seconds(1_700_000_000).unwrap();
    let later = Timestamp::from_epoch_seconds(1_700_000_300).unwrap();
    assert_eq!(later.seconds_since(&earlier), 300);
    assert_eq!(earlier.seconds_since(&later), -300);
    assert_eq!(earlier.seconds_since(&earlier), 0);
    assert_eq!(earlier.seconds_since_epoch(), 1_700_000_000);
    assert_eq!(Timestamp::from_epoch_seconds(0).unwrap().seconds_since_epoch(), 0);
}

#[test]
fn a_clock_renders_its_reading_as_a_timestamp() {
    let clock = TestClock(AtomicI64::new(1_700_000_000));
    assert_eq!(clock.unix_seconds().unwrap(), 1_700_000_000);
    assert_eq!(clock.now().unwrap().as_str(), "2023-11-14T22:13:20Z");
    clock.0.store(MAX_EPOCH_SECONDS + 1, Ordering::SeqCst);
    assert!(clock.now().is_err(), "a clock beyond the supported horizon was accepted");
    clock.0.store(-1, Ordering::SeqCst);
    assert!(clock.now().is_err(), "a clock before the epoch was accepted");
}

#[test]
fn second_conversions_clamp_rather_than_wrap() {
    assert_eq!(seconds_as_i64(0), 0);
    assert_eq!(seconds_as_i64(1_700_000_000), 1_700_000_000);
    assert_eq!(seconds_as_i64(u64::MAX), i64::MAX);
    assert_eq!(seconds_as_u32(-1), 0);
    assert_eq!(seconds_as_u32(i64::MIN), 0);
    assert_eq!(seconds_as_u32(42), 42);
    assert_eq!(seconds_as_u32(i64::MAX), u32::MAX);
}
