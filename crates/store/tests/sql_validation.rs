use shared_errors::{Error, Result};
use store::{
    MAX_TEXT_FIELD_BYTES, ProviderAccountRecord, ProviderAccountRegistration, validate_text_field,
};

use crate::sql_support::provider_account;

const OVERSIZED_TEXT_LENGTH: usize = MAX_TEXT_FIELD_BYTES + 1;
const EMPTY_FIELD_REASON: &str = "field must not be empty";
const OVERSIZED_FIELD_REASON: &str = "field exceeds its stored budget";
const CONTROL_CHARACTER_REASON: &str = "field must not contain control characters";
const INVALID_ORIGIN_REASON: &str = "provider account origin is not canonical for its host";
const PATH_LIKE_LOGIN_REASON: &str = "provider login must not look like a path";

fn assert_validation_reason(result: Result<()>, reason: &str) {
    assert!(matches!(result, Err(Error::Validation { reason: actual }) if actual == reason));
}

fn registration_from(account: &ProviderAccountRecord) -> ProviderAccountRegistration {
    ProviderAccountRegistration {
        provider_kind: account.provider_kind,
        deployment: account.deployment,
        host: account.host.clone(),
        origin: account.origin.clone(),
        remote_account_id: account.remote_account_id.clone(),
        credential_reference: account.credential_reference.clone(),
        login: account.login.clone(),
    }
}

#[test]
fn shared_text_validator_preserves_rejection_reasons() {
    assert!(validate_text_field("valid", MAX_TEXT_FIELD_BYTES).is_ok());
    assert_validation_reason(validate_text_field("", MAX_TEXT_FIELD_BYTES), EMPTY_FIELD_REASON);
    assert_validation_reason(
        validate_text_field(&"x".repeat(OVERSIZED_TEXT_LENGTH), MAX_TEXT_FIELD_BYTES),
        &format!(
            "{OVERSIZED_FIELD_REASON}: {OVERSIZED_TEXT_LENGTH} exceeds {MAX_TEXT_FIELD_BYTES}"
        ),
    );
    assert_validation_reason(
        validate_text_field("invalid\u{7f}", MAX_TEXT_FIELD_BYTES),
        CONTROL_CHARACTER_REASON,
    );
}

#[test]
fn shared_account_fields_preserve_validation_order() {
    let mut record = provider_account();
    let mut registration = registration_from(&record);

    record.origin = "http://github.com:80".to_string();
    record.remote_account_id.clear();
    record.login = Some("bad/login".to_string());
    registration.origin.clone_from(&record.origin);
    registration.remote_account_id.clone_from(&record.remote_account_id);
    registration.login.clone_from(&record.login);
    assert_validation_reason(record.validated(), INVALID_ORIGIN_REASON);
    assert_validation_reason(registration.validated(), INVALID_ORIGIN_REASON);

    record.origin = "https://github.com:443".to_string();
    registration.origin.clone_from(&record.origin);
    assert_validation_reason(record.validated(), EMPTY_FIELD_REASON);
    assert_validation_reason(registration.validated(), EMPTY_FIELD_REASON);

    record.remote_account_id = "4711".to_string();
    registration.remote_account_id.clone_from(&record.remote_account_id);
    assert_validation_reason(record.validated(), &format!("{PATH_LIKE_LOGIN_REASON}: bad/login"));
    assert_validation_reason(
        registration.validated(),
        &format!("{PATH_LIKE_LOGIN_REASON}: bad/login"),
    );

    record.login = None;
    registration.login = None;
    assert!(record.validated().is_ok());
    assert!(registration.validated().is_ok());
}
