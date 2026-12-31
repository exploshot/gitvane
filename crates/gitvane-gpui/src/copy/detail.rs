use super::HASH_REVEAL;

pub const TOOLTIP_LINE_BREAK: &str = "\n";

pub fn hash_reveal_tooltip(explanation: Option<&str>, sha: &str) -> String {
    let lines: Vec<&str> = explanation.into_iter().chain([HASH_REVEAL.as_str(), sha]).collect();
    lines.join(TOOLTIP_LINE_BREAK)
}

pub fn hash_copy_tooltip(sha: &str) -> String {
    format!("{}{TOOLTIP_LINE_BREAK}{sha}", super::DETAIL_COPY_FULL_HASH)
}

pub fn stat_additions(count: u32) -> String {
    format!("+{count}")
}

pub fn stat_deletions(count: u32) -> String {
    format!("−{count}")
}

pub fn stat_lfs(bytes: u64) -> String {
    format!("LFS {}", super::diff::image_bytes(bytes))
}
