use super::LeaseId;
#[test]
fn canonical_export_preserves_every_identifier_nibble() {
    let id = LeaseId([
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ]);
    let exported = id.to_hex();
    assert_eq!(exported.len(), 32);
    assert_eq!(exported, "00112233445566778899aabbccddeeff");
}
