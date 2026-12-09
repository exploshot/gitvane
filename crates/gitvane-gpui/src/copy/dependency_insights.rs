use super::plural;

pub const JOB_LOADING_DEPENDENCIES: &str = "Loading dependency analysis";
pub const DEPENDENCY_FAILED: &str = "Dependency analysis failed";
pub const DEPENDENCY_STATUS_CLEAR: &str = "No known vulnerabilities found";
pub const DEPENDENCY_STATUS_VULNERABLE: &str = "Known vulnerabilities found";
pub const DEPENDENCY_STATUS_UNKNOWN: &str = "Vulnerability status unknown";
pub const DEPENDENCY_STATUS_UNSUPPORTED: &str = "This dependency source cannot be analysed";
pub const DEPENDENCY_STATUS_STALE: &str = "Advisory data is out of date";
pub const DEPENDENCY_STATUS_OFFLINE: &str = "Advisory data is unavailable offline";
pub const DEPENDENCY_STATUS_ABSENT: &str = "Advisory data is unavailable";
pub const DEPENDENCY_STATUS_INVALID: &str = "Advisory data is invalid";
pub const DEPENDENCY_NO_ADVISORIES: &str = "no advisories";
pub const JOB_LOADING_DEPENDENCY_DETAIL: &str = "Loading dependency details";
pub const JOB_SCANNING_DEPENDENCIES: &str = "Scanning dependencies online";
pub const JOB_SYNCING_ADVISORY_CORPUS: &str = "Syncing advisory corpus";
pub const JOB_REFRESHING_ADVISORY_CORPUS: &str = "Keeping advisory corpus fresh";
pub const DEPENDENCY_DETAIL_FAILED: &str = "Dependency details could not be loaded";
pub const DEPENDENCY_SYNC_FAILED: &str = "Advisory corpus sync failed";
pub const DEPENDENCY_DETAILS: &str = "Details";
pub const DEPENDENCY_DETAIL_CLOSE: &str = "Close dependency details";
pub const DEPENDENCY_PINNED: &str = "Pinned";
pub const DEPENDENCY_NO_FINDINGS: &str = "No advisory records returned";
pub const DEPENDENCY_AFFECTED_VERSIONS: &str = "Exact affected versions";
pub const DEPENDENCY_UNKNOWN: &str = "unknown";
pub const DEPENDENCY_FIXED_IN: &str = "Fixed in";
pub const DEPENDENCY_REJECTED_RECORDS: &str = "Rejected advisory records";
pub const DEPENDENCY_RANGE_FIXED: &str = "fixed";
pub const DEPENDENCY_RANGE_LAST_AFFECTED: &str = "last affected (inclusive)";
pub const DEPENDENCY_RANGE_LIMIT: &str = "upper limit (exclusive)";
pub const DEPENDENCY_RANGE_SEMVER: &str = "Semantic version";
pub const DEPENDENCY_RANGE_ECOSYSTEM: &str = "Ecosystem version";
pub const DEPENDENCY_BASE_EVIDENCE: &str = "Base revision advisory evidence";
pub const DEPENDENCY_HEAD_EVIDENCE: &str = "Head revision advisory evidence";
pub const DEPENDENCY_HISTORY_TAG: &str = "History";
pub const DEPENDENCY_HISTORY_HINT: &str =
    "Historical dependencies checked against current advisories";
pub const DEPENDENCY_WORKING_TAG: &str = "Working tree";
pub const DEPENDENCY_WORKING_HINT: &str =
    "Committed dependencies checked against current advisories; uncommitted edits are not analysed";
pub const DEPENDENCY_REVIEW_TAG: &str = "Review";
pub const DEPENDENCY_REVIEW_HINT: &str =
    "Dependencies at the reviewed head checked against current advisories";
pub const DEPENDENCY_PR_TAG: &str = "PR";
pub const DEPENDENCY_PR_HINT: &str =
    "Dependencies at the pull request head checked against current advisories";
pub const DEPENDENCY_ONLINE_ON: &str = "Online";
pub const DEPENDENCY_ONLINE_OFF: &str = "Offline";
pub const DEPENDENCY_ONLINE_ENABLED_HINT: &str =
    "Online release lookup is enabled for public registry dependencies only.";
pub const DEPENDENCY_ONLINE_DISABLED_HINT: &str =
    "Online scan and release lookup are off. Advisory matching stays local.";
pub const DEPENDENCY_SETTINGS: &str = "Dependency settings";
pub const DEPENDENCY_SCAN: &str = "Analyze online";
pub const DEPENDENCY_MAJOR_UPGRADE: &str = "Major upgrade available";
pub const DEPENDENCY_COMPARE_TITLE: &str = "Compared with parent revision";
pub const DEPENDENCY_EVIDENCE_TITLE: &str = "Advisory evidence";
pub const DEPENDENCY_CORPUS_TITLE: &str = "Advisory corpus";
pub const DEPENDENCY_UNRESOLVED: &str = "unresolved";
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
        "{}{DEPENDENCY_SEPARATOR}{}",
        dependency_named_line("Within constraint", within),
        dependency_named_line("Latest stable", overall)
    )
}

pub fn dependency_range(
    kind: &str,
    introduced: &str,
    fixed: Option<&str>,
    last_affected: Option<&str>,
    limit: Option<&str>,
) -> String {
    let mut parts = vec![format!("{kind}: {introduced}")];
    for (label, bound) in [
        (DEPENDENCY_RANGE_FIXED, fixed),
        (DEPENDENCY_RANGE_LAST_AFFECTED, last_affected),
        (DEPENDENCY_RANGE_LIMIT, limit),
    ] {
        if let Some(bound) = bound {
            parts.push(format!("{label} {bound}"));
        }
    }
    parts.join(" ")
}

pub fn dependency_named_line(
    label: &str,
    names: impl IntoIterator<Item = impl AsRef<str>>,
) -> String {
    let joined: Vec<String> = names.into_iter().map(|name| name.as_ref().to_owned()).collect();
    let value = if joined.is_empty() { DEPENDENCY_UNKNOWN.to_owned() } else { joined.join(", ") };
    format!("{label}: {value}")
}

pub fn dependency_identity(name: &str, manifest_path: &str, source: &str) -> String {
    format!("{name} \u{2014} {manifest_path} ({source})")
}

pub fn dependency_corpus_records(records: u64, bytes: u64, budget: u64) -> String {
    format!("{records} records{DEPENDENCY_SEPARATOR}{bytes} of {budget} bytes")
}

pub fn dependency_corpus_state(freshness: &str, revision: Option<&str>) -> String {
    format!(
        "Freshness: {freshness}{DEPENDENCY_SEPARATOR}{}",
        dependency_named_line("Revision", revision)
    )
}

pub fn dependency_evidence_label(side: &str, ecosystem: &str) -> String {
    format!("{side}{DEPENDENCY_SEPARATOR}{ecosystem}")
}

pub const FETCHED_FORMAT: &str = "%b %-d, %Y, %-I:%M %p";
pub const FETCHED_UNAVAILABLE: &str = "timestamp unavailable";

pub fn dependency_corpus_fetched(label: &str) -> String {
    format!("Fetched at: {label}")
}

pub fn dependency_sync_failure(ecosystem: &str, message: &str) -> String {
    format!("{ecosystem}: {message}")
}

pub fn dependency_policies_heading(count: usize) -> String {
    format!("Policies ({count}, by expiry)")
}

pub fn dependency_policy_label(package: &str, version: &str) -> String {
    format!("{package} {version}")
}

pub fn dependency_policy_days_left(days: i64) -> String {
    format!("{days} d left")
}

pub const DEPENDENCY_VERSION_CURRENT: &str = "Current";
pub const DEPENDENCY_VERSION_WANTED: &str = "Wanted";
pub const DEPENDENCY_VERSION_LATEST: &str = "Latest";
pub const DEPENDENCY_VERSIONS_TITLE: &str = "Versions";
pub const DEPENDENCY_TIMELINE_TITLE: &str = "Release timeline";
pub const DEPENDENCY_ADVISORIES_TITLE: &str = "Advisories";
pub const DEPENDENCY_CHANGELOG_TITLE: &str = "Changelog";
pub const DEPENDENCY_CHANGELOG_UNAVAILABLE: &str = "No changelog is available for this package";
pub const DEPENDENCY_WHY_TITLE: &str = "Why it is here";
pub const DEPENDENCY_POLICY_CARDS_TITLE: &str = "Update policy";
pub const DEPENDENCY_POLICY_CARDS_NONE: &str = "No update policy applies to this package";
pub const DEPENDENCY_POLICY_SET_UNAVAILABLE: &str =
    "A policy needs a known latest version for this package";
pub fn dependency_policy_kind_label(kind: shared_types::PolicyKind) -> &'static str {
    match kind {
        shared_types::PolicyKind::Defer => DEPENDENCY_POLICY_KIND_DEFER,
        shared_types::PolicyKind::Skip => DEPENDENCY_POLICY_KIND_SKIP,
        shared_types::PolicyKind::Stay => DEPENDENCY_POLICY_KIND_STAY,
        shared_types::PolicyKind::Waiver => DEPENDENCY_POLICY_KIND_WAIVER,
    }
}

pub const DEPENDENCY_POLICY_KIND_DEFER: &str = "Defer";
pub const DEPENDENCY_POLICY_KIND_SKIP: &str = "Skip";
pub const DEPENDENCY_POLICY_KIND_STAY: &str = "Stay on major";
pub const DEPENDENCY_POLICY_REASON_LABEL: &str = "Reason";
pub const DEPENDENCY_POLICY_REASON_PLACEHOLDER: &str = "Why is this update held back?";
pub const DEPENDENCY_POLICY_SCOPE_LABEL: &str = "Scope";
pub const DEPENDENCY_POLICY_SCOPE_REPOSITORY: &str = "Whole repository";
pub const DEPENDENCY_POLICY_SCOPE_MANIFEST: &str = "This manifest only";
pub const DEPENDENCY_POLICY_DURATION_LABEL: &str = "Duration";
pub const DEPENDENCY_POLICY_WAIVER_TITLE: &str = "Advisory waiver";
pub const DEPENDENCY_POLICY_WAIVER_REASON_PLACEHOLDER: &str =
    "Why are these advisories acceptable for now?";
pub const DEPENDENCY_POLICY_WAIVER_ACK: &str = "I accept the risk of these advisories";
pub const DEPENDENCY_POLICY_HINT_READY: &str = "Ready to save.";
pub const DEPENDENCY_POLICY_MISSING_REASON: &str = "a reason";
pub const DEPENDENCY_POLICY_MISSING_WAIVER_REASON: &str = "a waiver reason";
pub const DEPENDENCY_POLICY_MISSING_ACK: &str = "the exposure acknowledgement";
pub const DEPENDENCY_POLICY_MISSING_EXPIRY_CAP: &str = "an expiry within 30 days";
pub const DEPENDENCY_POLICY_KIND_WAIVER: &str = "Waiver";
pub const DEPENDENCY_POLICY_WAIVER_CAP_NOTE: &str =
    "Hard maximum 30 days. Recorded as an osv-scanner ignoreUntil entry.";
pub const DEPENDENCY_POLICY_WAIVER_BOUND: &str =
    "Removing the policy it belongs to also removes this waiver.";
pub const DEPENDENCY_POLICY_NO_TARGET: &str = "Select a package with a known latest version first";
pub const DEPENDENCY_POLICY_STAY_UNAVAILABLE: &str = "No major update is available to stay on";
pub const DEPENDENCY_POLICY_INCOMPLETE: &str = "The policy form is incomplete";
pub const DEPENDENCY_POLICY_STALE: &str = "The policy list changed; select the package again";
pub const DEPENDENCY_POLICY_OPEN_FAILED: &str = "Dependency policy form could not be opened";
pub const DEPENDENCY_POLICY_DAY_UNREPRESENTABLE: &str = "The new expiry day is out of range";
pub const JOB_REMOVING_DEPENDENCY_POLICY: &str = "Removing dependency policy";
pub const JOB_EXTENDING_DEPENDENCY_POLICY: &str = "Extending dependency policy";
pub const DEPENDENCY_POLICY_CANCEL: &str = "Cancel";
pub const DEPENDENCY_POLICY_SAVE: &str = "Save policy";
pub const DEPENDENCY_POLICY_EXTEND: &str = "Extend";
pub const DEPENDENCY_POLICY_REMOVE: &str = "Remove";
pub const DEPENDENCY_POLICY_SAVED: &str = "Dependency policy saved";
pub const DEPENDENCY_POLICY_REMOVED: &str = "Dependency policy removed";
pub const DEPENDENCY_POLICY_SAVE_FAILED: &str = "Dependency policy could not be saved";
pub const DEPENDENCY_POLICY_REMOVE_FAILED: &str = "Dependency policy could not be removed";
pub const DEPENDENCY_POLICY_EXTEND_FAILED: &str = "Dependency policy could not be extended";
pub const DEPENDENCY_POLICY_IDENTITY_MISSING: &str =
    "Set a Git author identity before saving a dependency policy";
pub const JOB_SAVING_DEPENDENCY_POLICY: &str = "Saving dependency policy";

pub fn dependency_policy_hint(missing: &[&str]) -> String {
    if missing.is_empty() {
        DEPENDENCY_POLICY_HINT_READY.to_owned()
    } else {
        format!("Needs {}.", missing.join(", "))
    }
}

pub fn dependency_policy_advisory_summary(first: &str, more: usize) -> String {
    match more {
        0 => first.to_owned(),
        more => format!("{first} (+{more} more)"),
    }
}

pub fn dependency_timeline_cooldown_ends(date: &str) -> String {
    format!("cooldown ends {date}")
}

pub fn dependency_timeline_fixes(id: &str) -> String {
    format!("fixes {id}")
}

pub fn dependency_changelog_security(version: &str, id: &str, severity: Option<&str>) -> String {
    match severity {
        Some(severity) => format!("{version} \u{b7} Security: fixes {id} ({severity})"),
        None => format!("{version} \u{b7} Security: fixes {id}"),
    }
}

pub fn dependency_advisory_meta(summary: &str, fixed: &[String]) -> String {
    let fixed = (!fixed.is_empty()).then(|| format!("fixed in {}", fixed.join(", ")));
    [Some(summary.to_owned()).filter(|summary| !summary.is_empty()), fixed]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

pub fn dependency_changelog_update(current: &str, latest: &str, kind: &str) -> String {
    format!("{current} \u{2192} {latest} \u{b7} {kind} update")
}

pub fn dependency_policy_until(date: &str, days: i64) -> String {
    format!("Until {date} \u{b7} {days} d")
}

pub fn dependency_policy_extended(day: &str) -> String {
    format!("Dependency policy extended to {day}")
}

pub fn dependency_policy_waiver_headline(advisory: &str) -> String {
    format!("Waiver for {advisory}")
}

pub fn dependency_policy_meta(set_by: &str, scope: &str) -> String {
    format!("{set_by} \u{b7} {scope}")
}

pub fn dependency_why_direct(manifest: &str) -> String {
    format!("Declared directly in {manifest}")
}

pub fn dependency_why_transitive(parent: &str, manifest: &str) -> String {
    format!("Required by {parent} in {manifest}")
}

pub fn dependency_policy_duration(days: i64) -> String {
    format!("{days} d")
}
