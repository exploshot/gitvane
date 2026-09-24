use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_insights::MAX_DEPENDENCY_NAME_BYTES;

#[test]
fn dependency_name_length_has_one_typed_boundary() {
    assert!(crate::input::check_name_length(&"a".repeat(MAX_DEPENDENCY_NAME_BYTES)).is_ok());
    let name = "a".repeat(MAX_DEPENDENCY_NAME_BYTES + 1);
    assert!(matches!(
        crate::input::check_name_length(&name),
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::DependencyNameTooLong { length, limit }
        }) if length == name.len() && limit == MAX_DEPENDENCY_NAME_BYTES
    ));
}
