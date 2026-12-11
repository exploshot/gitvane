use std::path::Path;

use gitvane_core::stack_commands::path_to_utf8_owned;
use shared_errors::Error;

#[test]
fn repository_path_converter_preserves_utf8_path() {
    let path = Path::new("repository/path");

    assert_eq!(path_to_utf8_owned(path).unwrap(), "repository/path");
}

#[cfg(unix)]
#[test]
fn repository_path_converter_preserves_typed_non_utf8_refusal() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let raw_path = OsString::from_vec(vec![u8::MAX]);
    let path = Path::new(&raw_path);
    let result = path_to_utf8_owned(path);

    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "repository path is not valid UTF-8"
    ));
}
