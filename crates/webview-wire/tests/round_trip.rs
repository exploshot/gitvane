use webview_wire::{
    AppToHelper, FrameDescriptor, HelperToApp, PROTOCOL_VERSION, SlotId, decode, encode,
};

fn slot(index: u8) -> SlotId {
    SlotId::try_from(index).expect("slot in range")
}

#[test]
fn hello_round_trips_through_the_wire() {
    let sent = AppToHelper::Hello { version: PROTOCOL_VERSION };
    let frame = encode(&sent).expect("encode hello");
    let mut pending = frame;
    let received: AppToHelper = decode(&mut pending).expect("decode hello").expect("complete");
    assert_eq!(sent, received);
    assert!(pending.is_empty());
}

#[test]
fn taken_round_trips_through_the_wire() {
    let sent = AppToHelper::Taken { slot: slot(1) };
    let mut pending = encode(&sent).expect("encode taken");
    let received: AppToHelper = decode(&mut pending).expect("decode taken").expect("complete");
    assert_eq!(sent, received);
}

#[test]
fn frame_round_trips_through_the_wire() {
    let descriptor = FrameDescriptor::checked(slot(0), 1100, 900, 1100 * 4).expect("valid frame");
    let sent = HelperToApp::Frame { frame: descriptor };
    let mut pending = encode(&sent).expect("encode frame");
    let received: HelperToApp = decode(&mut pending).expect("decode frame").expect("complete");
    assert_eq!(sent, received);
    let HelperToApp::Frame { frame } = received else {
        panic!("expected a frame message");
    };
    assert_eq!(frame.width(), 1100);
    assert_eq!(frame.height(), 900);
    assert_eq!(frame.byte_len(), 1100 * 4 * 900);
}

#[test]
fn two_queued_messages_decode_one_at_a_time() {
    let first = AppToHelper::Hello { version: PROTOCOL_VERSION };
    let second = AppToHelper::Taken { slot: slot(1) };
    let mut pending = encode(&first).expect("encode first");
    pending.extend(encode(&second).expect("encode second"));
    let decoded_first: AppToHelper = decode(&mut pending).expect("decode first").expect("present");
    assert_eq!(decoded_first, first);
    assert!(!pending.is_empty());
    let decoded_second: AppToHelper =
        decode(&mut pending).expect("decode second").expect("present");
    assert_eq!(decoded_second, second);
    assert!(pending.is_empty());
}
