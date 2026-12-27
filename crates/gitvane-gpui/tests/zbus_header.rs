use zbus::message::Message;
use zbus::zvariant::LE;
use zbus::zvariant::serialized::{Context, Data};

#[test]
fn an_unknown_header_field_and_flag_are_skipped_and_the_next_field_is_read() {
    let fields = [
        1, 1, b'o', 0, 1, 0, 0, 0, b'/', 0, 0, 0, 0, 0, 0, 0, //
        10, 1, b'h', 0, 7, 0, 0, 0, //
        3, 1, b's', 0, 4, 0, 0, 0, b'P', b'i', b'n', b'g', 0,
    ];
    let mut bytes = vec![b'l', 1, 0x80, 1, 0, 0, 0, 0, 1, 0, 0, 0];
    bytes.extend(u32::try_from(fields.len()).unwrap().to_le_bytes());
    bytes.extend(fields);
    bytes.resize(bytes.len().next_multiple_of(8), 0);

    let data = Data::new(bytes, Context::new_dbus(LE, 0));
    let message = unsafe { Message::from_bytes(data) }.unwrap();

    assert_eq!(message.header().member().unwrap().as_str(), "Ping");
}
