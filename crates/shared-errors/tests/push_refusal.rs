use shared_errors::Error;

#[test]
fn non_fast_forward_display_names_ref_and_both_oids() {
    let error = Error::PushNonFastForward {
        remote_name: "origin".into(),
        branch_name: "refs/heads/main".into(),
        remote_oid: "1111111111111111111111111111111111111111".into(),
        local_oid: "2222222222222222222222222222222222222222".into(),
    };
    assert_eq!(
        error.to_string(),
        "push of 'refs/heads/main' to 'origin' refused: non-fast-forward (remote 1111111111111111111111111111111111111111, local 2222222222222222222222222222222222222222)"
    );
}
