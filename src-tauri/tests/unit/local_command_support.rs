use super::*;

#[test]
fn repository_path_and_identity_share_one_validated_value() {
    let path = Path::new("/fixture/repository");
    let (text, identity) = repository_identity(path).unwrap();
    assert_eq!(text, repository_path_str(path).unwrap());
    assert_eq!(identity.as_str(), text);
}

#[cfg(unix)]
#[test]
fn non_utf8_repository_path_keeps_the_validation_reason() {
    use std::os::unix::ffi::OsStringExt;

    let path = std::path::PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff]));
    match repository_identity(&path) {
        Err(Error::Validation { reason }) => assert_eq!(reason, NON_UTF8_REPOSITORY_PATH),
        other => panic!("expected path validation error, got {other:?}"),
    }
}

#[test]
fn timestamp_matches_the_system_clock_in_seconds() {
    let before = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let observed = unix_timestamp_secs(CLOCK_UNREPRESENTABLE).unwrap();
    let after = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    assert!(observed >= i64::try_from(before).unwrap());
    assert!(observed <= i64::try_from(after).unwrap());
}

#[test]
fn local_command_modules_have_no_duplicate_helpers() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let modules = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                matches!(
                    name,
                    "local_merge_commands.rs"
                        | "local_pull_request_commands.rs"
                        | "local_review_thread_commands.rs"
                )
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(modules.len(), 3, "expected three local command modules");
    let mut duplicates = Vec::new();
    for path in &modules {
        let source = std::fs::read_to_string(path).unwrap();
        let syntax = syn::parse_file(&source).unwrap();
        for item in syntax.items {
            if let syn::Item::Fn(function) = item {
                let name = function.sig.ident.to_string();
                if matches!(name.as_str(), "store" | "timestamp" | "repository_identity") {
                    duplicates.push((path.clone(), name));
                }
            }
        }
    }
    assert!(duplicates.is_empty(), "duplicate local command helpers: {duplicates:?}");
}
