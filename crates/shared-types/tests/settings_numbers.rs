use shared_errors::SettingsEditRejection;
use shared_types::settings_schema::{
    CountUnit, DurationUnit, NumberUnit, SETTING_DESCRIPTORS, SettingKind,
};

const REFRESH_KEY: &str = "performance.refreshIntervalMs";
const MILLISECONDS_PER_SECOND: u64 = 1_000;

fn duration_unit(key: &str) -> NumberUnit {
    SETTING_DESCRIPTORS
        .iter()
        .find_map(|descriptor| match descriptor.kind {
            SettingKind::Number { unit, .. } if descriptor.id.key() == key => Some(unit),
            _ => None,
        })
        .expect("numeric descriptor")
}

#[test]
fn duration_text_converts_to_the_native_unit_or_is_rejected() {
    let unit = duration_unit(REFRESH_KEY);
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
fn only_canonical_digit_grouping_is_parsed() {
    let unit = NumberUnit::Count(CountUnit::Commits);
    for text in ["1,,0", ",5", "1,00", "1,", "1,0000", "1234,567", "1,000,00", ", 5"] {
        assert_eq!(unit.parse(text), Err(SettingsEditRejection::NumberNotParsable), "{text}");
    }
    for (text, value) in [("1,000", 1_000), ("12,345,678", 12_345_678), ("12345678", 12_345_678)] {
        assert_eq!(unit.parse(text), Ok(value), "{text}");
    }
}
