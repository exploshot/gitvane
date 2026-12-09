use shared_errors::SettingsEditRejection;
use shared_types::settings_schema::{
    DurationUnit, NumberUnit, SETTING_DESCRIPTORS, SettingKind, group_digits,
};

const COARSE_RANGE: u64 = 1_000;
const NODE_LIMIT_KEY: &str = "performance.graphNodeLimit";
const REFRESH_KEY: &str = "performance.refreshIntervalMs";
const MILLISECONDS_PER_SECOND: u64 = 1_000;

struct Numeric {
    key: &'static str,
    min: u64,
    max: u64,
    step: u64,
    unit: NumberUnit,
}

fn numeric() -> Vec<Numeric> {
    SETTING_DESCRIPTORS
        .iter()
        .filter_map(|descriptor| match descriptor.kind {
            SettingKind::Number { min, max, step, unit } => {
                Some(Numeric { key: descriptor.id.key(), min, max, step, unit })
            }
            _ => None,
        })
        .collect()
}

#[test]
fn every_wide_numeric_descriptor_has_a_step_above_one() {
    let descriptors = numeric();
    assert!(!descriptors.is_empty());
    let wide: Vec<&Numeric> =
        descriptors.iter().filter(|number| number.max - number.min > COARSE_RANGE).collect();
    assert!(!wide.is_empty());
    for number in wide {
        assert!(number.step > 1, "{} steps by {}", number.key, number.step);
    }
}

#[test]
fn every_step_fits_inside_its_range() {
    let descriptors = numeric();
    assert!(!descriptors.is_empty());
    for number in descriptors {
        assert!(number.step >= 1 && number.step <= number.max - number.min, "{}", number.key);
    }
}

#[test]
fn every_numeric_bound_round_trips_through_its_formatted_text() {
    let descriptors = numeric();
    assert!(!descriptors.is_empty());
    for number in descriptors {
        let sampled = [number.min, number.min + number.step, number.max - number.step, number.max];
        for value in sampled {
            assert_eq!(number.unit.parse(&number.unit.format(value)), Ok(value), "{}", number.key);
        }
    }
}

#[test]
fn counts_use_digit_grouping() {
    let node_limit = numeric().into_iter().find(|number| number.key == NODE_LIMIT_KEY);
    let node_limit = node_limit.expect("node limit descriptor");
    assert_eq!(node_limit.unit.format(node_limit.max), "200,000 commits");
    assert_eq!(group_digits(0), "0");
    assert_eq!(group_digits(999), "999");
    assert_eq!(group_digits(1_000), "1,000");
    assert_eq!(group_digits(1_234_567), "1,234,567");
}

#[test]
fn durations_use_the_largest_exact_unit() {
    let unit = NumberUnit::Duration(DurationUnit::Milliseconds);
    assert_eq!(unit.format(15_000), "15 s");
    assert_eq!(unit.format(60_000), "1 min");
    assert_eq!(unit.format(90_000), "90 s");
    assert_eq!(unit.format(1_500), "1500 ms");
    assert_eq!(NumberUnit::Duration(DurationUnit::Hours).format(24), "24 h");
    assert_eq!(NumberUnit::Duration(DurationUnit::Seconds).format(3_600), "1 h");
}

#[test]
fn duration_text_converts_to_the_native_unit_or_is_rejected() {
    let refresh = numeric().into_iter().find(|number| number.key == REFRESH_KEY);
    let unit = refresh.expect("refresh descriptor").unit;
    assert_eq!(unit.parse("15 s"), Ok(15 * MILLISECONDS_PER_SECOND));
    assert_eq!(unit.parse("2min"), Ok(120 * MILLISECONDS_PER_SECOND));
    assert_eq!(unit.parse("15000"), Ok(15_000));
    assert_eq!(unit.parse("15000 ms"), Ok(15_000));
    assert_eq!(unit.parse("1,500 ms"), Ok(1_500));
    let seconds = NumberUnit::Duration(DurationUnit::Seconds);
    assert_eq!(seconds.parse("1500 ms"), Err(SettingsEditRejection::NumberNotWhole));
    assert_eq!(seconds.parse("2000 ms"), Ok(2));
    assert_eq!(seconds.parse("2 fortnights"), Err(SettingsEditRejection::NumberUnitMismatch));
    assert_eq!(unit.parse(""), Err(SettingsEditRejection::NumberNotParsable));
    assert_eq!(unit.parse("s"), Err(SettingsEditRejection::NumberNotParsable));
    assert_eq!(unit.parse("-5 s"), Err(SettingsEditRejection::NumberNotParsable));
}

#[test]
fn count_text_accepts_grouping_and_its_own_label_only() {
    let unit = NumberUnit::Count("commits");
    assert_eq!(unit.parse("50,000"), Ok(50_000));
    assert_eq!(unit.parse("50000 commits"), Ok(50_000));
    assert_eq!(unit.parse("50000 COMMITS"), Ok(50_000));
    assert_eq!(unit.parse("50000 bytes"), Err(SettingsEditRejection::NumberUnitMismatch));
    assert_eq!(unit.parse("fifty"), Err(SettingsEditRejection::NumberNotParsable));
    assert_eq!(unit.parse("18446744073709551616"), Err(SettingsEditRejection::NumberOutOfRange));
}

#[test]
fn only_canonical_digit_grouping_is_parsed() {
    let unit = NumberUnit::Count("commits");
    for text in ["1,,0", ",5", "1,00", "1,", "1,0000", "1234,567", "1,000,00", ", 5"] {
        assert_eq!(unit.parse(text), Err(SettingsEditRejection::NumberNotParsable), "{text}");
    }
    for (text, value) in [("1,000", 1_000), ("12,345,678", 12_345_678), ("12345678", 12_345_678)] {
        assert_eq!(unit.parse(text), Ok(value), "{text}");
    }
}

#[test]
fn bytes_use_binary_units_and_round_trip() {
    let unit = NumberUnit::Bytes;
    assert_eq!(unit.format(1_073_741_824), "1 GiB");
    assert_eq!(unit.format(67_108_864), "64 MiB");
    assert_eq!(unit.format(536_870_912), "512 MiB");
    assert_eq!(unit.format(1_536), "1,536 B");
    for value in [0_u64, 1, 1_536, 1_048_576, 67_108_864, 8_589_934_592] {
        assert_eq!(unit.parse(&unit.format(value)), Ok(value), "{value}");
    }
    assert_eq!(unit.parse("2 gib"), Ok(2 * 1_073_741_824));
    assert_eq!(unit.parse("100"), Ok(100));
    assert_eq!(unit.parse("5 fortnights"), Err(SettingsEditRejection::NumberUnitMismatch));
}
