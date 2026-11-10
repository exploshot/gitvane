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
                Some(Numeric { key: descriptor.key, min, max, step, unit })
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
        for value in [number.min, number.max] {
            assert_eq!(
                number.unit.parse(&number.unit.format(value)),
                Some(value),
                "{}",
                number.key
            );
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
    assert_eq!(unit.parse("15 s"), Some(15 * MILLISECONDS_PER_SECOND));
    assert_eq!(unit.parse("2min"), Some(120 * MILLISECONDS_PER_SECOND));
    assert_eq!(unit.parse("15000"), Some(15_000));
    assert_eq!(unit.parse("15000 ms"), Some(15_000));
    let seconds = NumberUnit::Duration(DurationUnit::Seconds);
    assert_eq!(seconds.parse("1500 ms"), None);
    assert_eq!(seconds.parse("2 fortnights"), None);
    assert_eq!(unit.parse(""), None);
    assert_eq!(unit.parse("s"), None);
    assert_eq!(unit.parse("-5 s"), None);
}

#[test]
fn count_text_accepts_grouping_and_its_own_label_only() {
    let unit = NumberUnit::Count("commits");
    assert_eq!(unit.parse("50,000"), Some(50_000));
    assert_eq!(unit.parse("50000 commits"), Some(50_000));
    assert_eq!(unit.parse("50000 COMMITS"), Some(50_000));
    assert_eq!(unit.parse("50000 bytes"), None);
    assert_eq!(unit.parse("fifty"), None);
    assert_eq!(unit.parse("18446744073709551616"), None);
}
