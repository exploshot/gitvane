use super::{LeaseError, LeaseId};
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
#[test]
fn from_hex_round_trips_to_hex_output() {
    let id = LeaseId([
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ]);
    let hex = id.to_hex();
    let parsed = match LeaseId::from_hex(&hex) {
        Ok(parsed) => parsed,
        Err(error) => panic!("expected round-trip parse, got {error:?}"),
    };
    assert_eq!(parsed, id);
    assert_eq!(parsed.to_hex(), hex);
}
#[test]
fn from_hex_rejects_wrong_length_and_non_hex_input() {
    for candidate in ["", "aa", &"ab".repeat(15), &"ab".repeat(17), &"zz".repeat(16)] {
        let result = LeaseId::from_hex(candidate);
        assert!(
            matches!(result, Err(LeaseError::InvalidInput)),
            "expected InvalidInput for {candidate:?}, got {result:?}"
        );
    }
}
