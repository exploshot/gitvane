pub const OWNERSHIP_TITLE: &str = "CODEOWNERS coverage gaps";
pub const OWNERSHIP_NO_GAPS: &str = "Every hotspot file has a matching owner rule.";
pub const OWNERSHIP_ABSENT: &str = "No CODEOWNERS file was found.";
pub const OWNERSHIP_UNAVAILABLE: &str = "CODEOWNERS coverage is unavailable.";
pub const JOB_LOADING_OWNERSHIP: &str = "Loading CODEOWNERS coverage";

pub fn ownership_unavailable(reason: &str) -> String {
    format!("CODEOWNERS coverage is unavailable: {reason}")
}

fn counted(count: u32, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub fn ownership_directory_detail(files: u32) -> String {
    counted(files, "uncovered hotspot file", "uncovered hotspot files")
}

pub fn ownership_file_detail(commits: u32) -> String {
    counted(commits, "commit", "commits")
}
