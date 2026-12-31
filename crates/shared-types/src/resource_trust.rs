use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;

const ROOT_UID: u32 = 0;
const SINGLE_LINK: u64 = 1;
const GROUP_OR_OTHER_WRITE: u32 = 0o022;
const OTHER_WRITE: u32 = 0o002;
const STICKY: u32 = 0o1000;

pub fn unwritable_by_others_directory(metadata: &Metadata, effective_uid: u32) -> bool {
    let mode = metadata.mode();
    metadata.is_dir()
        && [ROOT_UID, effective_uid].contains(&metadata.uid())
        && (mode & GROUP_OR_OTHER_WRITE == 0
            || (metadata.uid() == ROOT_UID && mode & STICKY != 0 && mode & OTHER_WRITE == 0))
}

pub fn unwritable_by_others_file(metadata: &Metadata, effective_uid: u32) -> bool {
    let owner = metadata.uid();
    metadata.is_file()
        && metadata.mode() & GROUP_OR_OTHER_WRITE == 0
        && (owner == ROOT_UID || (owner == effective_uid && metadata.nlink() == SINGLE_LINK))
}
