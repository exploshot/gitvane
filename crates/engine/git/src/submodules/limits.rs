use std::time::Duration;

pub(super) const MAX_SUBMODULE_ENTRIES: usize = 256;
pub(super) const MAX_GITMODULES_BYTES: u64 = 65_536;
pub(super) const MAX_GITMODULES_LINES: usize = 4_096;
pub(super) const MAX_GITMODULES_STANZAS: usize = 512;
pub(super) const MAX_SUBMODULE_NAME_BYTES: usize = 512;
pub(super) const MAX_SUBMODULE_PATH_BYTES: usize = 1_024;
pub(super) const MAX_SUBMODULE_PATH_DEPTH: usize = 16;
pub(super) const MAX_URL_BYTES: usize = 2_048;

pub(super) const MAX_HEAD_TREE_ENTRIES: usize = 100_000;
pub(super) const MAX_HEAD_TREE_DEPTH: usize = 32;
pub(super) const MAX_INDEX_ENTRIES_SCANNED: usize = 200_000;
pub(super) const MAX_GITFILE_BYTES: u64 = 4_096;

pub(super) const MAX_CHILD_INDEX_BYTES: u64 = 64 * 1_024 * 1_024;
pub(super) const MAX_CHILD_INDEX_ENTRIES: usize = 200_000;
pub(super) const MAX_CHILD_HEAD_TREE_ENTRIES: usize = 200_000;
pub(super) const MAX_CHILD_WALK_ENTRIES: usize = 50_000;
pub(super) const MAX_CHILD_WALK_DEPTH: usize = 32;
pub(super) const MAX_DIRTY_FINDINGS: u32 = 512;
pub(super) const MAX_CONTENT_CHECK_FILES: usize = 256;
pub(super) const MAX_CONTENT_FILE_BYTES: u64 = 8 * 1_024 * 1_024;
pub(super) const MAX_CONTENT_TOTAL_BYTES: u64 = 64 * 1_024 * 1_024;
pub(super) const MAX_LINK_TARGET_BYTES: u64 = 4_096;
pub(super) const MAX_IGNORE_QUERIES: usize = 20_000;

pub(super) const READ_CHUNK_BYTES: usize = 64 * 1_024;
pub(super) const CANCEL_CHECK_INTERVAL: usize = 256;
pub(super) const DIRTY_TIME_BUDGET: Duration = Duration::from_secs(3);

pub(super) const GITLINK_MODE: i32 = 0o160_000;
pub(super) const REGULAR_FILE_MODE: u32 = 0o100_644;
pub(super) const EXECUTABLE_FILE_MODE: u32 = 0o100_755;
pub(super) const SYMLINK_MODE: u32 = 0o120_000;
pub(super) const OWNER_EXECUTE_BIT: u32 = 0o100;
