use webview_wire::{AppToHelper, PROTOCOL_VERSION, decode, encode};

#[test]
fn a_partial_length_prefix_waits_for_more_bytes() {
    let whole = encode(&AppToHelper::Hello { version: PROTOCOL_VERSION }).expect("encode hello");
    let mut pending = whole[..2].to_vec();
    assert!(decode::<AppToHelper>(&mut pending).expect("no error yet").is_none());
    assert_eq!(pending.len(), 2);
}

#[test]
fn a_complete_prefix_with_no_body_yet_waits() {
    let whole = encode(&AppToHelper::Hello { version: PROTOCOL_VERSION }).expect("encode hello");
    let mut pending = whole[..4].to_vec();
    assert!(decode::<AppToHelper>(&mut pending).expect("no error yet").is_none());
    assert_eq!(pending.len(), 4);
}

#[test]
fn bytes_arriving_one_at_a_time_eventually_decode() {
    let sent = AppToHelper::Hello { version: PROTOCOL_VERSION };
    let whole = encode(&sent).expect("encode hello");
    let mut pending = Vec::new();
    let mut decoded = None;
    for byte in whole {
        pending.push(byte);
        decoded = decode::<AppToHelper>(&mut pending).expect("no error during trickle");
    }
    assert_eq!(decoded, Some(sent));
    assert!(pending.is_empty());
}
