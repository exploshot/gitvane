use webview_wire::{
    KeyValue, MAX_KEYVAL, MAX_POINTER_COORDINATE, MAX_PRESS_COUNT, MAX_RUN_SCRIPT_BYTES,
    MAX_SCRIPT_CHANNEL_BYTES, MAX_SCRIPT_MESSAGE_UTF16_UNITS, MAX_SCRIPT_SOURCE_BYTES, PagePoint,
    PageRunScript, PageScriptChannel, PageScriptMessageLimit, PageScriptSource, PageScriptText,
    PageScrollDelta, PressCount,
};

#[test]
fn a_pointer_coordinate_past_the_bound_or_non_finite_is_refused() {
    assert!(PagePoint::checked(0.0, 0.0).is_ok());
    assert!(PagePoint::checked(MAX_POINTER_COORDINATE, MAX_POINTER_COORDINATE).is_ok());
    assert!(PagePoint::checked(MAX_POINTER_COORDINATE + 1.0, 0.0).is_err());
    assert!(PagePoint::checked(f64::NAN, 0.0).is_err());
    assert!(PagePoint::checked(f64::INFINITY, 0.0).is_err());
}

#[test]
fn a_scroll_delta_past_the_bound_or_non_finite_is_refused() {
    assert!(PageScrollDelta::checked(0.0, 0.0, true).is_ok());
    assert!(PageScrollDelta::checked(f64::NAN, 0.0, false).is_err());
}

#[test]
fn a_press_count_is_bounded_to_a_plausible_click_run() {
    assert!(PressCount::try_from(1).is_ok());
    assert!(PressCount::try_from(MAX_PRESS_COUNT).is_ok());
    assert!(PressCount::try_from(0).is_err());
    assert!(PressCount::try_from(MAX_PRESS_COUNT + 1).is_err());
}

#[test]
fn a_keyval_past_the_unicode_keysym_range_is_refused() {
    assert!(KeyValue::try_from(0x20).is_ok());
    assert!(KeyValue::try_from(MAX_KEYVAL).is_ok());
    assert!(KeyValue::try_from(MAX_KEYVAL + 1).is_err());
}

#[test]
fn a_script_source_past_its_byte_limit_is_refused() {
    let fits = "x".repeat(MAX_SCRIPT_SOURCE_BYTES);
    let overflows = "x".repeat(MAX_SCRIPT_SOURCE_BYTES + 1);
    assert!(PageScriptSource::try_from(fits).is_ok());
    assert!(PageScriptSource::try_from(overflows).is_err());
}

#[test]
fn a_run_script_past_its_byte_limit_is_refused() {
    let fits = "x".repeat(MAX_RUN_SCRIPT_BYTES);
    let overflows = "x".repeat(MAX_RUN_SCRIPT_BYTES + 1);
    assert!(PageRunScript::try_from(fits).is_ok());
    assert!(PageRunScript::try_from(overflows).is_err());
}

#[test]
fn a_script_channel_must_be_a_short_ascii_identifier() {
    assert!(PageScriptChannel::try_from("gitvanePreview".to_owned()).is_ok());
    assert!(PageScriptChannel::try_from(String::new()).is_err());
    assert!(PageScriptChannel::try_from("has space".to_owned()).is_err());
    assert!(PageScriptChannel::try_from("x".repeat(MAX_SCRIPT_CHANNEL_BYTES + 1)).is_err());
}

#[test]
fn a_script_message_limit_must_be_positive_and_bounded() {
    assert!(PageScriptMessageLimit::try_from(1).is_ok());
    assert!(PageScriptMessageLimit::try_from(0).is_err());
    assert!(
        PageScriptMessageLimit::try_from(u32::try_from(MAX_SCRIPT_MESSAGE_UTF16_UNITS).unwrap())
            .is_ok()
    );
}

#[test]
fn a_script_text_past_its_utf16_unit_limit_is_refused() {
    let fits = "x".repeat(MAX_SCRIPT_MESSAGE_UTF16_UNITS);
    let overflows = "x".repeat(MAX_SCRIPT_MESSAGE_UTF16_UNITS + 1);
    assert!(PageScriptText::try_from(fits).is_ok());
    assert!(PageScriptText::try_from(overflows).is_err());
}
