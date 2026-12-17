use gitvane_gpui::model::with_trailer_breaks;

const SOURCE: &str =
    "Route the health check\nthrough the proxy.\n\nSigned-off-by: A\nReviewed-by: B";
const EXPECTED: &str =
    "Route the health check\nthrough the proxy.\n\nSigned-off-by: A\\\nReviewed-by: B";

#[test]
fn trailers_keep_their_lines_and_prose_stays_as_source() {
    assert_eq!(with_trailer_breaks(SOURCE), EXPECTED);
}
