use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{Error, ErrorClass};

const REASON: &str = "credential file must not be readable by group or others";

#[test]
fn credential_file_refusal_keeps_its_refused_class_across_ipc() {
    let refusal = Error::CredentialFile { reason: REASON };
    assert_eq!(refusal.class(), ErrorClass::Refused);
    let error = IpcError::from(refusal);
    assert_eq!(error.code, IpcErrorCode::CredentialFileRefused);
    assert_ne!(error.code, IpcErrorCode::Credential);
}
