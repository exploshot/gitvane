pub(super) const BYTES_PER_MIB: usize = 1024 * 1024;

pub fn source_too_large() -> String {
    super::source_too_large_line(engine_git::MAX_EDIT_BYTES / BYTES_PER_MIB)
}
