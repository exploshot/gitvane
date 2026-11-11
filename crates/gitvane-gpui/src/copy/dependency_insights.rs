pub const DEPENDENCY_TITLE: &str = "Dependency insights";
pub const JOB_LOADING_DEPENDENCIES: &str = "Loading dependency analysis";
pub const DEPENDENCY_FAILED: &str = "Dependency analysis failed";
pub const DEPENDENCY_HISTORY_TAG: &str = "History";
pub const DEPENDENCY_ONLINE_ON: &str = "Online";
pub const DEPENDENCY_ONLINE_OFF: &str = "Offline";
pub const DEPENDENCY_STATUS_CLEAR: &str = "No known vulnerabilities found";
pub const DEPENDENCY_STATUS_VULNERABLE: &str = "Known vulnerabilities found";
pub const DEPENDENCY_STATUS_UNKNOWN: &str = "Vulnerability status unknown";
pub const DEPENDENCY_STATUS_UNSUPPORTED: &str = "This dependency source cannot be analysed";
pub const DEPENDENCY_STATUS_STALE: &str = "Advisory data is out of date";
pub const DEPENDENCY_STATUS_OFFLINE: &str = "Advisory data is unavailable offline";
pub const DEPENDENCY_STATUS_FAILED: &str = "Dependency analysis failed";
pub const DEPENDENCY_STATUS_ABSENT: &str = "Advisory data is unavailable";
pub const DEPENDENCY_NO_ADVISORIES: &str = "no advisories";
const DEPENDENCY_SEPARATOR: &str = " · ";

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub fn dependency_summary_line(dependencies: usize, advisories: usize, clear: bool) -> String {
    let mut parts = vec![plural(dependencies, "dependency", "dependencies")];
    if advisories > 0 {
        parts.push(plural(advisories, "advisory", "advisories"));
    } else if clear {
        parts.push(DEPENDENCY_NO_ADVISORIES.to_owned());
    }
    parts.join(DEPENDENCY_SEPARATOR)
}
