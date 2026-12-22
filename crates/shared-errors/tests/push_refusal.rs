use shared_errors::Error;

#[test]
fn non_fast_forward_display_names_ref_and_both_oids() {
    let error = Error::PushNonFastForward {
        remote_name: "origin".into(),
        branch_name: "refs/heads/main".into(),
        remote_oid: Some("1111111111111111111111111111111111111111".into()),
        local_oid: "2222222222222222222222222222222222222222".into(),
    };
    assert_eq!(
        error.to_string(),
        "push of 'refs/heads/main' to 'origin' refused: non-fast-forward (remote 1111111111111111111111111111111111111111, local 2222222222222222222222222222222222222222); to overwrite deliberately pass --expected-remote-oid 1111111111111111111111111111111111111111"
    );
}

#[test]
fn non_fast_forward_without_advertised_oid_is_explicit() {
    let error = Error::PushNonFastForward {
        remote_name: "origin".into(),
        branch_name: "main".into(),
        remote_oid: None,
        local_oid: "2222222222222222222222222222222222222222".into(),
    };
    assert_eq!(
        error.to_string(),
        "push of 'main' to 'origin' refused: non-fast-forward (remote not advertised, local 2222222222222222222222222222222222222222); to overwrite deliberately pass --expected-remote-oid not advertised"
    );
}

#[test]
fn hook_rejection_names_the_remote_hook_and_output() {
    let error = Error::PushHookRejected {
        remote_name: "origin".into(),
        hook: "pre-push".into(),
        stderr: "lint failed".into(),
    };
    assert_eq!(error.to_string(), "the pre-push hook refused the push to 'origin': lint failed");
    let error = Error::ReferenceTransactionHookRejected { stderr: "policy refused".into() };
    assert_eq!(
        error.to_string(),
        "the reference-transaction hook refused the update: policy refused"
    );
    assert_eq!(error.code(), "reference_transaction_hook_rejected");
    assert_eq!(error.class(), shared_errors::ErrorClass::Refused);
    assert_eq!(shared_errors::error_class_for_code(error.code()), Some(error.class()));
}
