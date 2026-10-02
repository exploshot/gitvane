#[path = "../src/patch_header.rs"]
mod patch_header;

const ZERO_LENGTH_RANGE_CASE_COUNT: usize = 2;

#[test]
fn parses_zero_length_ranges_at_nonzero_positions() {
    let cases = [
        (b"@@ -4,0 +5 @@ insertion".as_slice(), (4, 0, 5, 1)),
        (b"@@ -5 +4,0 @@ deletion".as_slice(), (5, 1, 4, 0)),
    ];
    assert!(cases.len() >= ZERO_LENGTH_RANGE_CASE_COUNT);

    for (header, coordinates) in cases {
        assert_eq!(patch_header::parse_hunk_header(header).expect("valid zero range"), coordinates);
    }
}
