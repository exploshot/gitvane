use shared_errors::{Error, Result, StackRejection};

pub const STACK_NAV_BEGIN_MARKER: &str = "<!-- gitvane:stack-nav:begin -->";
pub const STACK_NAV_END_MARKER: &str = "<!-- gitvane:stack-nav:end -->";

pub(crate) fn assert_markers_well_formed(body: &str) -> Result<()> {
    let begins: Vec<usize> = find_all(body, STACK_NAV_BEGIN_MARKER);
    let ends: Vec<usize> = find_all(body, STACK_NAV_END_MARKER);
    match (begins.as_slice(), ends.as_slice()) {
        ([], []) => Ok(()),
        ([begin], [end]) if end > begin => Ok(()),
        _ => Err(Error::Stack {
            reason: StackRejection::StackNavigationMarkersCorrupted { branch_name: String::new() },
        }),
    }
}

fn find_all(haystack: &str, needle: &str) -> Vec<usize> {
    haystack.match_indices(needle).map(|(index, _)| index).collect()
}
