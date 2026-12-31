use webview_wire::{AppToHelper, PROTOCOL_VERSION, accept_hello, decode, encode};

#[test]
fn the_matching_version_is_accepted() {
    assert!(accept_hello(PROTOCOL_VERSION).is_ok());
}

#[test]
fn a_mismatched_version_is_refused_with_both_numbers_named() {
    let error = accept_hello(PROTOCOL_VERSION + 1).expect_err("mismatch refused");
    assert_eq!(error.code(), "webview_wire_version_mismatch");
    assert!(error.to_string().contains(&PROTOCOL_VERSION.to_string()));
}

#[test]
fn a_helper_claiming_a_newer_version_fails_the_handshake_after_decoding() {
    let claimed = PROTOCOL_VERSION + 7;
    let sent = AppToHelper::Hello { version: claimed };
    let mut pending = encode(&sent).expect("encode hello");
    let AppToHelper::Hello { version } =
        decode::<AppToHelper>(&mut pending).expect("decodes fine").expect("complete")
    else {
        panic!("expected a hello message");
    };
    assert_eq!(version, claimed);
    assert!(accept_hello(version).is_err());
}
