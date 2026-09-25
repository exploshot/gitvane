use super::{canonical_oid, parsed_canonical_oid, CanonicalOidFailure};
use shared_errors::Error;

const REASON: &str = "noncanonical test oid";
const VALID_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const UPPERCASE_OID: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const ZERO_OID: &str = "0000000000000000000000000000000000000000";

#[test]
fn canonical_oid_accepts_only_full_lowercase_nonzero_oids() {
    assert_eq!(canonical_oid(VALID_OID, REASON).expect("canonical oid").to_string(), VALID_OID);
    let uppercase = canonical_oid(UPPERCASE_OID, REASON).expect_err("uppercase oid");
    assert!(matches!(uppercase, Error::Validation { reason } if reason == REASON));
    let zero = canonical_oid(ZERO_OID, REASON).expect_err("zero oid");
    assert!(matches!(zero, Error::Validation { reason } if reason == REASON));
    let error = canonical_oid("invalid", REASON).expect_err("malformed oid");
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn parsed_canonical_oid_distinguishes_invalid_and_noncanonical_values() {
    assert_eq!(parsed_canonical_oid(VALID_OID).expect("canonical oid").to_string(), VALID_OID);
    assert!(matches!(parsed_canonical_oid("invalid"), Err(CanonicalOidFailure::Invalid(_))));
    assert!(matches!(parsed_canonical_oid(UPPERCASE_OID), Err(CanonicalOidFailure::NonCanonical)));
}
