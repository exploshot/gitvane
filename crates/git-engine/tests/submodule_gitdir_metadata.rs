#[path = "../src/submodules/gitdir_metadata.rs"]
mod gitdir_metadata;

use shared_types::SubmoduleRefusal;

#[test]
fn metadata_failure_is_reported_as_unreadable_gitdir() {
    let metadata: std::io::Result<std::fs::Metadata> =
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));

    assert_eq!(gitdir_metadata::is_directory(metadata), Err(SubmoduleRefusal::GitdirUnreadable));
}
