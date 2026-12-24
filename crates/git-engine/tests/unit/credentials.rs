use super::{GitCredential, SecretBytes};

#[test]
fn basic_authorization_encodes_user_and_password() {
    let credential = GitCredential::UserPassPlaintext {
        username: "ada".to_owned(),
        secret: SecretBytes::from(b"s3cret".to_vec()),
    };
    let header = credential.basic_authorization().unwrap();
    assert_eq!(header.as_ascii(), b"Basic YWRhOnMzY3JldA==");
    assert_eq!(format!("{header:?}"), "SecretHeader(<redacted>)");
}

#[test]
fn only_user_pass_plaintext_yields_an_authorization_header() {
    assert!(GitCredential::DefaultHelper.basic_authorization().is_err());
    assert!(GitCredential::Username { username: "ada".to_owned() }.basic_authorization().is_err());
    assert!(GitCredential::SshAgent { username: "ada".to_owned() }.basic_authorization().is_err());
}
