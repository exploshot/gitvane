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
pub const DEPENDENCY_STATUS_INVALID: &str = "Advisory data is invalid";
pub const DEPENDENCY_NO_ADVISORIES: &str = "no advisories";
pub const JOB_LOADING_DEPENDENCY_DETAIL: &str = "Loading dependency details";
pub const JOB_SCANNING_DEPENDENCIES: &str = "Scanning dependencies online";
pub const JOB_SYNCING_ADVISORY_CORPUS: &str = "Syncing advisory corpus";
pub const DEPENDENCY_DETAIL_FAILED: &str = "Dependency details could not be loaded";
pub const DEPENDENCY_SYNC_FAILED: &str = "Advisory corpus sync failed";
pub const DEPENDENCY_DETAILS: &str = "Details";
pub const DEPENDENCY_DETAIL_CLOSE: &str = "Close dependency details";
pub const DEPENDENCY_CARD_CLOSE: &str = "Close dependency card";
pub const DEPENDENCY_PINNED: &str = "Pinned";
pub const DEPENDENCY_HISTORY_TOOLTIP: &str =
    "Historical dependencies checked against current advisories";
pub const DEPENDENCY_ONLINE_ENABLED_TOOLTIP: &str =
    "Online release lookup is enabled for public registry dependencies only.";
pub const DEPENDENCY_ONLINE_DISABLED_TOOLTIP: &str =
    "Online scan and release lookup are off. Advisory matching stays local.";
pub const DEPENDENCY_SCAN_ONLINE: &str = "Scan public dependencies online";
pub const DEPENDENCY_NO_FINDINGS: &str = "No advisory records returned";
pub const DEPENDENCY_AFFECTED_VERSIONS: &str = "Exact affected versions";
pub const DEPENDENCY_RANGES: &str = "Affected ranges";
pub const DEPENDENCY_RANGE_SEMVER: &str = "Semantic version";
pub const DEPENDENCY_RANGE_ECOSYSTEM: &str = "Ecosystem version";
pub const DEPENDENCY_BASE_EVIDENCE: &str = "Base revision advisory evidence";
pub const DEPENDENCY_HEAD_EVIDENCE: &str = "Head revision advisory evidence";
pub const DEPENDENCY_SETTINGS: &str = "Dependency settings";
pub const DEPENDENCY_REFRESH: &str = "Refresh";
pub const DEPENDENCY_SCAN: &str = "Analyze online";
pub const DEPENDENCY_SYNC: &str = "Sync corpus";
pub const DEPENDENCY_MAJOR_UPGRADE: &str = "Major upgrade available";
pub const DEPENDENCY_COMPARE_TITLE: &str = "Compared with parent revision";
pub const DEPENDENCY_EVIDENCE_TITLE: &str = "Advisory evidence";
pub const DEPENDENCY_CORPUS_TITLE: &str = "Advisory corpus";
pub const DEPENDENCY_UNRESOLVED: &str = "unresolved";
pub const DEPENDENCY_NONE: &str = "none";
pub const DEPENDENCY_WITHDRAWN: &str = "withdrawn";
pub const DEPENDENCY_RELEASE_UNKNOWN: &str = "Release information unavailable";
pub const DEPENDENCY_RELEASE_OFFLINE: &str = "Release information unavailable offline";
pub const DEPENDENCY_RELEASE_UNSUPPORTED: &str = "Release information unsupported";
pub const DEPENDENCY_SEVERITY_UNAVAILABLE: &str = "Severity unavailable";
pub const DEPENDENCY_SCALE_CVSS3: &str = "CVSS 3";
pub const DEPENDENCY_SCALE_CVSS4: &str = "CVSS 4";
pub const DEPENDENCY_SCALE_ECOSYSTEM: &str = "Ecosystem severity";
pub const DEPENDENCY_FRESH: &str = "fresh";
pub const DEPENDENCY_STALE: &str = "stale";
pub const DEPENDENCY_ABSENT: &str = "absent";
pub const DEPENDENCY_INVALID: &str = "invalid";
pub const DEPENDENCY_INTRODUCED: &str = "Introduced advisories";
pub const DEPENDENCY_FIXED: &str = "Fixed advisories";
pub const DEPENDENCY_UNCHANGED: &str = "Unchanged advisories";
pub const DEPENDENCY_ADDED: &str = "Added dependencies";
pub const DEPENDENCY_REMOVED: &str = "Removed dependencies";
pub const DEPENDENCY_INCOMPARABLE: &str = "Incomparable dependencies";
const DEPENDENCY_SEPARATOR: &str = " · ";
const DEPENDENCY_ARROW: &str = "→";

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

pub fn dependency_versions(declared: &str, resolved: Option<&str>) -> String {
    match resolved {
        Some(version) => format!("{declared} {DEPENDENCY_ARROW} {version}"),
        None => format!("{declared} ({DEPENDENCY_UNRESOLVED})"),
    }
}

pub fn dependency_release(within: Option<&str>, overall: Option<&str>) -> String {
    format!(
        "Within constraint: {}{DEPENDENCY_SEPARATOR}Latest stable: {}",
        version_or_none(within),
        version_or_none(overall)
    )
}

fn version_or_none(version: Option<&str>) -> String {
    match version {
        Some(version) => version.to_owned(),
        None => DEPENDENCY_NONE.to_owned(),
    }
}

pub fn dependency_finding_fixed(fixed: &[String]) -> String {
    if fixed.is_empty() {
        format!("Fixed in: {DEPENDENCY_NONE}")
    } else {
        format!("Fixed in: {}", fixed.join(", "))
    }
}

pub fn dependency_affected_versions(versions: &[String]) -> String {
    if versions.is_empty() {
        format!("{DEPENDENCY_AFFECTED_VERSIONS}: {DEPENDENCY_NONE}")
    } else {
        format!("{DEPENDENCY_AFFECTED_VERSIONS}: {}", versions.join(", "))
    }
}

pub fn dependency_range(
    kind: &str,
    introduced: &str,
    fixed: Option<&str>,
    last_affected: Option<&str>,
    limit: Option<&str>,
) -> String {
    let mut parts = vec![format!("{kind}: {introduced}")];
    if let Some(fixed) = fixed {
        parts.push(format!("{DEPENDENCY_ARROW} fixed {fixed}"));
    }
    if let Some(last) = last_affected {
        parts.push(format!("last affected (inclusive) {last}"));
    }
    if let Some(limit) = limit {
        parts.push(format!("upper limit (exclusive) {limit}"));
    }
    parts.join(" ")
}

pub fn dependency_named_line(label: &str, names: &[impl AsRef<str>]) -> String {
    if names.is_empty() {
        return format!("{label}: {DEPENDENCY_NONE}");
    }
    let joined: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    format!("{label}: {}", joined.join(", "))
}

pub fn dependency_identity(name: &str, manifest_path: &str) -> String {
    format!("{name} — {manifest_path}")
}

pub fn dependency_evidence_line(side: &str, ecosystem: &str, state: &str, fetched: &str) -> String {
    format!(
        "{side} · {ecosystem}: {state}{DEPENDENCY_SEPARATOR}{}",
        dependency_corpus_fetched(fetched)
    )
}

pub fn dependency_evidence_missing(side: &str) -> String {
    format!("{side}: {DEPENDENCY_STATUS_ABSENT}")
}

pub fn dependency_count_line(label: &str, count: impl std::fmt::Display) -> String {
    format!("{label}: {count}")
}

pub fn dependency_corpus_records(records: u64, bytes: u64, budget: u64) -> String {
    format!("{records} records{DEPENDENCY_SEPARATOR}{bytes} of {budget} bytes")
}

pub fn dependency_corpus_state(freshness: &str, revision: Option<&str>) -> String {
    format!("Freshness: {freshness}{DEPENDENCY_SEPARATOR}Revision: {}", version_or_none(revision))
}

pub const FETCHED_FORMAT: &str = "%b %-d, %Y, %-I:%M %p";
pub const FETCHED_UNAVAILABLE: &str = "timestamp unavailable";

pub fn dependency_corpus_fetched(label: &str) -> String {
    format!("Fetched at: {label}")
}

pub fn dependency_sync_failure(ecosystem: &str, message: &str) -> String {
    format!("{ecosystem}: {message}")
}
