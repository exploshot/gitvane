use webview_wire::{AppToHelper, MAX_MESSAGE_BYTES, MESSAGE_LENGTH_PREFIX_BYTES, SlotId, decode};

fn prefixed(body_len: u32) -> Vec<u8> {
    body_len.to_be_bytes().to_vec()
}

#[test]
fn a_declared_length_past_the_limit_is_refused_without_waiting_for_a_body() {
    let mut pending = prefixed(u32::MAX);
    let error = decode::<AppToHelper>(&mut pending).expect_err("hostile length refused");
    assert_eq!(error.code(), "webview_wire_message_too_large");
    assert_eq!(pending.len(), MESSAGE_LENGTH_PREFIX_BYTES);
}

#[test]
fn a_declared_length_one_past_the_limit_is_refused() {
    let mut pending = prefixed(u32::try_from(MAX_MESSAGE_BYTES).expect("fits u32") + 1);
    assert!(decode::<AppToHelper>(&mut pending).is_err());
}

#[test]
fn a_declared_length_at_the_limit_only_waits_for_its_body() {
    let mut pending = prefixed(u32::try_from(MAX_MESSAGE_BYTES).expect("fits u32"));
    let outcome = decode::<AppToHelper>(&mut pending).expect("within limit, incomplete body");
    assert!(outcome.is_none());
}

#[test]
fn a_slot_outside_the_allowed_count_is_refused() {
    let error = SlotId::try_from(2).expect_err("two slots are the hard limit");
    assert_eq!(error.code(), "webview_wire_slot_out_of_range");
}

#[test]
fn a_frame_message_with_impossible_raw_dimensions_is_refused_not_accepted() {
    let body = br#"{"type":"frame","frame":{"slot":0,"width":4294967295,"height":4294967295,"stride":4294967295}}"#;
    let mut pending = prefixed(u32::try_from(body.len()).expect("fits u32"));
    pending.extend_from_slice(body);
    let error =
        decode::<webview_wire::HelperToApp>(&mut pending).expect_err("rejected, not panicked");
    assert_eq!(error.code(), "webview_wire_malformed");
}
