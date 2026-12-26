use std::fs::File;
use std::path::{Component, Path};

use rustix::fs::{Mode, OFlags, open, openat};

const WALK_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

pub(crate) fn open_directory_without_links(path: &Path) -> Option<File> {
    let mut directory = File::from(open("/", WALK_FLAGS, Mode::empty()).ok()?);
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                directory = File::from(openat(&directory, name, WALK_FLAGS, Mode::empty()).ok()?);
            }
            _ => return None,
        }
    }
    Some(directory)
}
