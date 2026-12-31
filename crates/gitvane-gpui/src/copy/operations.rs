use super::INTEGRATION_MORE_COMMITS;

const BYTES_PER_MIB: u64 = 1024 * 1024;

pub fn conflict_large_file(bytes: u64) -> String {
    super::conflict_large(bytes.div_ceil(BYTES_PER_MIB))
}

pub fn conflict_submodule(oid: &str) -> String {
    let short: String = crate::model::short_oid(oid);
    super::conflict_submodule_at(short)
}

pub fn session_label(source: &str, target: &str, operation: &str) -> String {
    format!("{source} -> {target} ({operation})")
}

pub fn marked(mark: &str, label: &str) -> String {
    format!("{mark} {label}")
}

pub fn conflict_hunk_label(index: usize, state: &str) -> String {
    super::conflict_hunk(index + 1, state)
}

pub fn conflict_take_side(side_name: &str) -> String {
    super::conflict_take(side_name)
}

pub fn conflict_take_whole(side_name: &str) -> String {
    super::conflict_take_file(side_name)
}

pub fn rebase_summary(steps: usize, onto: &str) -> String {
    super::rebase_steps_onto(steps, onto)
}

pub fn integration_commits(source: u32, target: u32) -> String {
    super::integration_commit_counts(source, target)
}

pub fn dirty_paths(label: &str, paths: &[String], omitted: usize) -> String {
    let listed = paths.join(", ");
    if omitted == 0 {
        format!("{label}: {listed}")
    } else {
        format!("{label}: {listed} (+{omitted})")
    }
}

pub fn rebase_page(page: usize, pages: usize) -> String {
    super::rebase_steps_page(page + 1, pages)
}

pub fn integration_more(remaining: u32) -> String {
    super::integration_remaining(INTEGRATION_MORE_COMMITS, remaining)
}
