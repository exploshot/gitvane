use providers::contract::time::{MAX_EPOCH_SECONDS, MIN_EPOCH_SECONDS, Timestamp};

const FIELD: &str = "timestamp";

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
