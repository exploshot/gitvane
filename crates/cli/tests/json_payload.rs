use gitvane_cli::commands::json_payload::parse;
use serde::Deserialize;
use shared_errors::Error;

const LABEL: &str = "payload is invalid";
const OVERSIZED: &str = "payload exceeds the size limit";
const TEST_BYTE_BUDGET: usize = 1;

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Payload {
    count: u64,
}

#[test]
fn shared_parser_preserves_json_validation_behavior() {
    let valid: Payload = parse(r#"{"count":7}"#, LABEL, None).expect("valid payload");
    assert_eq!(valid, Payload { count: 7 });

    let malformed = parse::<Payload>(r#"{"count":"bad"}"#, LABEL, None)
        .expect_err("wrong field type must fail");
    assert!(
        matches!(malformed, Error::Validation { reason } if reason.starts_with(LABEL) && reason.contains("count"))
    );

    let trailing =
        parse::<Payload>(r#"{"count":7} true"#, LABEL, None).expect_err("trailing data must fail");
    assert!(matches!(trailing, Error::Validation { reason } if reason.starts_with(LABEL)));

    let oversized =
        parse::<Payload>(r#"{"count":7}"#, LABEL, Some((TEST_BYTE_BUDGET, OVERSIZED)))
        .expect_err("oversized payload must fail");
    assert!(matches!(oversized, Error::Validation { reason } if reason == OVERSIZED));
}
