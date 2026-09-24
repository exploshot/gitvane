use shared_types::{
    validate_id, validate_oid, validate_repository_path, validate_text, MAX_REVIEW_ID_BYTES,
    MAX_REVIEW_PATH_BYTES,
};

#[test]
fn shared_review_text_validation_enforces_length_and_controls() {
    assert!(validate_text("account-1", MAX_REVIEW_PATH_BYTES, "account").is_ok());
    assert!(validate_text("", MAX_REVIEW_PATH_BYTES, "account").is_err());
    assert!(validate_text("account\n1", MAX_REVIEW_PATH_BYTES, "account").is_err());
    assert!(validate_text(
        &"a".repeat(MAX_REVIEW_PATH_BYTES + 1),
        MAX_REVIEW_PATH_BYTES,
        "account"
    )
    .is_err());
}

#[test]
fn shared_review_path_validation_rejects_unsafe_components() {
    assert!(validate_repository_path("src/runtime.rs", "path").is_ok());
    assert!(validate_repository_path("src/../runtime.rs", "path").is_err());
    assert!(validate_repository_path("src/.GIT/config", "path").is_err());
    assert!(validate_repository_path("C:/runtime.rs", "path").is_err());
    assert!(validate_repository_path("src\\runtime.rs", "path").is_err());
    assert!(validate_repository_path("/src/runtime.rs", "path").is_err());
}

#[test]
fn shared_review_id_and_oid_validation_enforces_formats() {
    assert!(validate_id("file-001", "id").is_ok());
    assert!(validate_id("-file", "id").is_err());
    assert!(validate_id("File", "id").is_err());
    assert!(validate_id(&"a".repeat(MAX_REVIEW_ID_BYTES + 1), "id").is_err());
    assert!(validate_oid(&"a".repeat(40), "oid").is_ok());
    assert!(validate_oid(&"a".repeat(64), "oid").is_ok());
    assert!(validate_oid(&"a".repeat(39), "oid").is_err());
    assert!(validate_oid(&"z".repeat(40), "oid").is_err());
}
