use shared_errors::Error;
use workspace_runtime::mutations::MutationResult;
use workspace_runtime::reads::ReadResult;

#[test]
fn generated_accessors_preserve_values_and_mismatch_errors() {
    assert_eq!(ReadResult::ChangeToken("token".to_owned()).into_change_token().unwrap(), "token");
    assert!(matches!(
        ReadResult::ChangeToken("token".to_owned()).into_status(),
        Err(Error::Validation { reason })
            if reason == "repository read response does not match its operation"
    ));
    assert!(MutationResult::IgnoreFile(()).into_ignore_file().is_ok());
    assert!(matches!(
        MutationResult::IgnoreFile(()).into_discard_hunk(),
        Err(Error::Validation { reason })
            if reason == "repository mutation response does not match its operation"
    ));
}
