use providers::contract::auth::{ApiToken, REDACTED};

const TOKEN: &str = "fixture-youtrack-token-never-live";

#[test]
fn token_is_never_rendered_or_serialized() {
    let token = ApiToken::new(TOKEN).expect("token");
    assert_eq!(format!("{token:?}"), REDACTED);
    assert_eq!(format!("{token}"), REDACTED);
    assert!(!format!("{token:?}").contains(TOKEN));
}
