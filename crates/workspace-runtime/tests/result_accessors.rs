use shared_errors::Error;
use workspace_runtime::mutations::MutationResult;
use workspace_runtime::reads::ReadResult;

const ORIGINAL_ACCESSOR_COUNT: usize = 71;

#[test]
fn all_original_accessors_use_the_shared_generator() {
    let sources = [
        include_str!("../src/reads.rs"),
        include_str!("../src/mutations.rs"),
        include_str!("../src/transport.rs"),
    ];
    assert_eq!(sources.len(), 3);
    let generated = sources
        .iter()
        .flat_map(|source| source.lines())
        .filter(|line| line.trim_start().starts_with("into_") && line.contains(" => "))
        .count();
    let handwritten = sources
        .iter()
        .flat_map(|source| source.lines())
        .filter(|line| line.trim_start().starts_with("pub fn into_"))
        .count();
    assert!(generated >= ORIGINAL_ACCESSOR_COUNT);
    assert_eq!(handwritten, 0);
}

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
