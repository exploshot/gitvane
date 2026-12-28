use super::{ARROW, DOT_SEPARATOR, plural};

pub const JOB_LOADING_DEPENDENCIES: &str = "Loading dependency analysis";
pub const DEPENDENCY_FAILED: &str = "Dependency analysis failed";
pub const DEPENDENCY_STATUS_CLEAR: &str = "No known vulnerabilities found";
pub const DEPENDENCY_STATUS_VULNERABLE: &str = "Known vulnerabilities found";
pub const DEPENDENCY_STATUS_UNKNOWN: &str = "Vulnerability status unknown";
pub const DEPENDENCY_STATUS_UNSUPPORTED: &str = "This dependency source cannot be analysed";
pub const DEPENDENCY_STATUS_STALE: &str = "Advisory data is out of date";
pub const DEPENDENCY_STATUS_OFFLINE: &str = "Advisory data is unavailable offline";
pub const DEPENDENCY_STATUS_NOT_CHECKED: &str = "Advisory data is not downloaded yet";
pub const DEPENDENCY_STATUS_PATH_UNAVAILABLE: &str = "Repository path unavailable";
pub const DEPENDENCY_STATUS_REPOSITORY_UNAVAILABLE: &str = "Repository unavailable";
pub const DEPENDENCY_STATUS_REVISION_UNAVAILABLE: &str = "Revision not available locally";
pub const DEPENDENCY_STATUS_MANIFEST_UNREADABLE: &str = "This manifest could not be read";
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

pub fn dependency_summary_line(dependencies: usize, advisories: usize, clear: bool) -> String {
    let mut parts = vec![plural(dependencies, "dependency", "dependencies")];
    if advisories > 0 {
        parts.push(plural(advisories, "advisory", "advisories"));
    } else if clear {
        parts.push(DEPENDENCY_NO_ADVISORIES.to_owned());
    }
    parts.join(DOT_SEPARATOR)
}

pub fn dependency_versions(declared: &str, resolved: Option<&str>) -> String {
    match resolved {
        Some(version) => format!("{declared} {ARROW} {version}"),
        None => format!("{declared} ({DEPENDENCY_UNRESOLVED})"),
    }
}

pub fn dependency_release(within: Option<&str>, overall: Option<&str>) -> String {
    format!(
        "{}{DOT_SEPARATOR}{}",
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
    format!("{}{DOT_SEPARATOR}{bytes} of {budget} bytes", plural(records, "record", "records"))
}

pub fn dependency_corpus_state(freshness: &str, revision: Option<&str>) -> String {
    format!("Freshness: {freshness}{DOT_SEPARATOR}{}", dependency_named_line("Revision", revision))
}

pub fn dependency_evidence_label(side: &str, ecosystem: &str) -> String {
    format!("{side}{DOT_SEPARATOR}{ecosystem}")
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
pub fn dependency_advisories_heading(count: usize) -> String {
    format!("Advisories {count} on current")
}

pub fn dependency_used_by(count: usize) -> String {
    format!("Used by {} in this workspace", plural(count, "package", "packages"))
}
pub const DEPENDENCY_CHANGELOG_TITLE: &str = "Changelog";
pub const DEPENDENCY_CHANGELOG_UNAVAILABLE: &str = "No changelog is available for this package";
pub const DEPENDENCY_WHY_TITLE: &str = "Why it is here";
pub const DEPENDENCY_POLICY_CARDS_TITLE: &str = "Update policy";
pub const DEPENDENCY_POLICY_CARDS_NONE: &str = "No update policy applies to this package";
pub fn dependency_requirement(requirement: &str) -> String {
    format!("requirement {requirement}")
}

pub fn dependency_policy_action(
    kind: shared_types::PolicyKind,
    current: &str,
    latest: &str,
) -> String {
    match kind {
        shared_types::PolicyKind::Defer => format!("{DEPENDENCY_POLICY_KIND_DEFER} {latest} for…"),
        shared_types::PolicyKind::Skip => format!("{DEPENDENCY_POLICY_KIND_SKIP} {latest}"),
        shared_types::PolicyKind::Stay => {
            let series = match current.split('.').collect::<Vec<_>>().as_slice() {
                ["0", minor, ..] => format!("0.{minor}.x"),
                [major, ..] => format!("{major}.x"),
                [] => current.to_owned(),
            };
            format!("Stay on {series}")
        }
        shared_types::PolicyKind::Waiver => DEPENDENCY_POLICY_ACCEPT_RISK.to_owned(),
    }
}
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
pub const DEPENDENCY_POLICY_ACCEPT_REASON_PLACEHOLDER: &str = "Why is this risk accepted?";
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
pub const DEPENDENCY_POLICY_DATE_PLACEHOLDER: &str = "Custom date YYYY-MM-DD";
pub const DEPENDENCY_POLICY_MISSING_DATE: &str = "a date as YYYY-MM-DD";
pub const DEPENDENCY_POLICY_MISSING_FUTURE_EXPIRY: &str = "a future expiry";
pub const DEPENDENCY_POLICY_MISSING_EXPIRY_HORIZON: &str = "an expiry within 3650 days";
pub const DEPENDENCY_POLICY_KIND_WAIVER: &str = "Waiver";
pub const DEPENDENCY_POLICY_ACCEPT_RISK: &str = "Accept risk\u{2026}";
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
pub const DEPENDENCY_POLICY_SAVE: &str = "Save policy";
pub const DEPENDENCY_POLICY_EXTEND: &str = "Extend";
pub const DEPENDENCY_POLICY_REMOVE: &str = "Remove";
pub const DEPENDENCY_POLICY_SAVED: &str = "Dependency policy saved";
pub const DEPENDENCY_POLICY_REMOVED: &str = "Dependency policy removed";
pub const JOB_SAVING_DEPENDENCY_COOLDOWN: &str = "Saving dependency cooldown";
pub const DEPENDENCY_COOLDOWN_SAVED: &str = "Dependency cooldown saved";
pub const DEPENDENCY_COOLDOWN_SAVE_FAILED: &str = "Dependency cooldown could not be saved";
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

pub const DEPENDENCY_CHANGELOG_INCOMPLETE: &str = "Incomplete";
pub const DEPENDENCY_CHANGELOG_INCOMPLETE_ABOUT: &[&str] = &[
    "Some releases or their dates are missing here.",
    "npm gives dates only with a hold time set and not for very large packages; offline, nothing \
     is looked up.",
    "Pre-releases, withdrawn releases and releases without a date are not listed.",
];
pub const DEPENDENCY_CHANGELOG_SEPARATOR: &str = " \u{b7} ";

pub fn dependency_changelog_security(id: &str, severity: Option<&str>) -> String {
    match severity {
        Some(severity) => format!("Security: fixes {id} ({severity})"),
        None => format!("Security: fixes {id}"),
    }
}

pub fn dependency_changelog_downgrade(from: &str, to: &str, kind: &str) -> String {
    format!("{from} \u{2192} {to} \u{b7} {kind} downgrade")
}

pub fn dependency_changelog_hidden(count: usize) -> String {
    match count {
        1 => "1 earlier release not shown".to_owned(),
        count => format!("{count} earlier releases not shown"),
    }
}

pub fn dependency_manifests_more(count: usize) -> String {
    format!("and {count} more")
}

pub const DEPENDENCY_ADVISORY_FIXED_IN: &str = "fixed in";
pub const DEPENDENCY_ADVISORY_OPEN_FAILED: &str = "Could not open the advisory in the browser";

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

pub fn dependency_policy_duration(days: i64) -> String {
    format!("{days} d")
}
