#[path = "../src/path_identity.rs"]
mod path_identity;
#[allow(dead_code)]
#[path = "../src/validation.rs"]
mod validation;

#[test]
fn canonical_oid_hex_accepts_only_full_lowercase_ascii_hex() {
    let valid = "a".repeat(validation::CANONICAL_OID_HEX_LEN);
    assert!(validation::is_canonical_oid_hex(&valid));
    assert!(!validation::is_canonical_oid_hex(&valid.to_uppercase()));
    assert!(!validation::is_canonical_oid_hex(&valid[..valid.len() - 1]));
    assert!(!validation::is_canonical_oid_hex(&format!("{}g", &valid[1..])));
    assert!(!validation::is_canonical_oid_hex(&format!("é{}", &valid[2..])));
}
