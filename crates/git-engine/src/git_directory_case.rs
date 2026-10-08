use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaseSensitivity {
    Sensitive,
    Insensitive,
}

pub(crate) fn path_is_within_directory(
    target: &Path,
    directory: &Path,
    case_sensitivity: CaseSensitivity,
) -> bool {
    let mut target_components = target.components();
    directory.components().all(|component| {
        target_components.next().is_some_and(|candidate| match case_sensitivity {
            CaseSensitivity::Sensitive => candidate == component,
            CaseSensitivity::Insensitive => candidate
                .as_os_str()
                .as_bytes()
                .eq_ignore_ascii_case(component.as_os_str().as_bytes()),
        })
    })
}
