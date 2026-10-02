#[path = "../src/patch_header.rs"]
mod patch_header;

#[test]
fn parses_zero_length_ranges_at_nonzero_positions() {
    assert_eq!(
        patch_header::parse_hunk_header(b"@@ -4,0 +5 @@ insertion").expect("valid insertion range"),
        (4, 0, 5, 1)
    );
    assert_eq!(
        patch_header::parse_hunk_header(b"@@ -5 +4,0 @@ deletion").expect("valid deletion range"),
        (5, 1, 4, 0)
    );
}
