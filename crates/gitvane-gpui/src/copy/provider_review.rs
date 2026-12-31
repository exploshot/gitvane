pub fn review_folder_progress(reviewed: usize, total: usize) -> String {
    format!("{reviewed}/{total}")
}

pub fn review_tree_progress(loaded: usize, total: Option<u64>) -> String {
    match total.filter(|total| *total >= loaded as u64) {
        Some(total) => super::review_tree_loaded(loaded, total),
        None => loaded.to_string(),
    }
}

pub fn review_list_item_name(number: u64) -> String {
    format!("#{number}")
}
pub fn review_sync_notices_missed(count: u64) -> String {
    super::review_sync_missed(count)
}

pub fn review_heading(number: u64, title: &str) -> String {
    format!("#{number} {title}")
}

pub fn review_footer_label(full_path: &str, number: u64) -> String {
    format!("{full_path} \u{b7} #{number}")
}

pub fn review_files_capped(missing: Option<u64>, limit: usize) -> String {
    match missing {
        Some(missing) => super::review_files_hidden(missing, limit),
        None => super::review_files_some_hidden(limit),
    }
}

pub fn review_local_comments_refused(paths: &[&str]) -> String {
    super::review_local_comments_refused_line(paths.join(", "))
}

pub const REVIEW_PATCH_SUFFIX: &str = ".patch";
