#[allow(dead_code)]
#[path = "../src/submodules/gitdir_metadata.rs"]
mod gitdir_metadata;
#[allow(dead_code)]
#[path = "../src/submodules/limits.rs"]
mod limits;
#[allow(dead_code)]
#[path = "../src/submodules/safe_read.rs"]
mod safe_read;

use safe_read::{Located, OpenMode, Resolver};
use shared_types::SubmoduleRefusal;

#[test]
fn metadata_failure_is_reported_as_unreadable_gitdir() {
    let metadata: std::io::Result<std::fs::Metadata> =
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));

    assert_eq!(gitdir_metadata::is_directory(metadata), Err(SubmoduleRefusal::GitdirUnreadable));

    let root = tempfile::tempdir().expect("temporary gitdir root");
    let mut resolver = Resolver::new(root.path());
    let located = resolver.locate("in-root-gitdir", OpenMode::Read);
    assert_eq!(
        gitdir_metadata::opened_file(located).err(),
        Some(SubmoduleRefusal::GitdirUnreadable)
    );
    assert_eq!(
        gitdir_metadata::opened_file(Located::Unreadable).err(),
        Some(SubmoduleRefusal::GitdirUnreadable)
    );
}
