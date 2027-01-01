use super::{
    COMMON_DEFER, COMMON_PATH, COMMON_SKIP, COMMON_UNKNOWN_2, DEPENDENCY_LABEL_UNSUPPORTED,
    DEPENDENCY_NO_ADVISORIES, DEPENDENCY_POLICY_ACCEPT_RISK, DEPENDENCY_POLICY_HINT_READY,
    DEPENDENCY_POLICY_KIND_STAY, DEPENDENCY_POLICY_KIND_WAIVER, DEPENDENCY_RANGE_FIXED,
    DEPENDENCY_RANGE_LAST_AFFECTED, DEPENDENCY_RANGE_LIMIT, DEPENDENCY_SOURCE_PRIVATE_REGISTRY,
    DEPENDENCY_SOURCE_REGISTRY, SUBMODULE_SCHEME_GIT,
};

use crate::symbols::{ARROW, DOT_SEPARATOR};
use shared_types::PackageSource;

pub const DEPENDENCY_DETAILS: &str = "Details";

pub fn dependency_summary_line(dependencies: usize, advisories: usize, clear: bool) -> String {
    let mut parts = vec![super::dependency_count(dependencies)];
    if advisories > 0 {
        parts.push(super::advisory_count(advisories));
    } else if clear {
        parts.push(DEPENDENCY_NO_ADVISORIES.to_owned());
    }
    parts.join(DOT_SEPARATOR)
}

pub fn dependency_versions(declared: &str, resolved: Option<&str>) -> String {
    match resolved {
        Some(version) => format!("{declared} {ARROW} {version}"),
        None => super::dependency_unresolved(declared),
    }
}

pub fn dependency_release(within: Option<&str>, overall: Option<&str>) -> String {
    format!(
        "{}{DOT_SEPARATOR}{}",
        dependency_named_line(&super::DEPENDENCY_WITHIN_CONSTRAINT, within),
        dependency_named_line(&super::DEPENDENCY_LATEST_STABLE, overall)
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
    let value = if joined.is_empty() { COMMON_UNKNOWN_2.to_owned() } else { joined.join(", ") };
    format!("{label}: {value}")
}

pub fn package_source_label(source: PackageSource) -> ::texts::Text {
    match source {
        PackageSource::Registry => DEPENDENCY_SOURCE_REGISTRY,
        PackageSource::Git => SUBMODULE_SCHEME_GIT,
        PackageSource::Path => COMMON_PATH,
        PackageSource::PrivateRegistry => DEPENDENCY_SOURCE_PRIVATE_REGISTRY,
        PackageSource::Unsupported => DEPENDENCY_LABEL_UNSUPPORTED,
    }
}

pub fn dependency_identity(name: &str, manifest_path: &str, source: &str) -> String {
    format!("{name} \u{2014} {manifest_path} ({source})")
}

pub fn dependency_corpus_records(records: u64, bytes: u64, budget: u64) -> String {
    format!(
        "{}{DOT_SEPARATOR}{}",
        super::dependency_record_count(records),
        super::dependency_bytes_of(bytes, budget)
    )
}

pub fn dependency_corpus_state(freshness: &str, revision: Option<&str>) -> String {
    format!(
        "{}{DOT_SEPARATOR}{}",
        super::dependency_freshness(freshness),
        dependency_named_line("Revision", revision)
    )
}

pub fn dependency_evidence_label(side: &str, ecosystem: &str) -> String {
    format!("{side}{DOT_SEPARATOR}{ecosystem}")
}

pub fn dependency_sync_failure(ecosystem: &str, message: &str) -> String {
    format!("{ecosystem}: {message}")
}

pub fn dependency_policy_label(package: &str, version: &str) -> String {
    format!("{package} {version}")
}

pub fn dependency_used_by(count: usize) -> String {
    super::dependency_used_by_count(count)
}
pub fn dependency_requirement(requirement: &str) -> String {
    super::dependency_requirement_line(requirement)
}

pub fn dependency_policy_action(
    kind: shared_types::PolicyKind,
    current: &str,
    latest: &str,
) -> String {
    match kind {
        shared_types::PolicyKind::Defer => super::dependency_defer_for(COMMON_DEFER, latest),
        shared_types::PolicyKind::Skip => format!("{COMMON_SKIP} {latest}"),
        shared_types::PolicyKind::Stay => {
            let series = match current.split('.').collect::<Vec<_>>().as_slice() {
                ["0", minor, ..] => format!("0.{minor}.x"),
                [major, ..] => format!("{major}.x"),
                [] => current.to_owned(),
            };
            super::dependency_stay_on(series)
        }
        shared_types::PolicyKind::Waiver => DEPENDENCY_POLICY_ACCEPT_RISK.to_owned(),
    }
}
pub fn dependency_policy_kind_label(kind: shared_types::PolicyKind) -> ::texts::Text {
    match kind {
        shared_types::PolicyKind::Defer => COMMON_DEFER,
        shared_types::PolicyKind::Skip => COMMON_SKIP,
        shared_types::PolicyKind::Stay => DEPENDENCY_POLICY_KIND_STAY,
        shared_types::PolicyKind::Waiver => DEPENDENCY_POLICY_KIND_WAIVER,
    }
}

pub fn dependency_policy_hint(missing: &[&str]) -> String {
    if missing.is_empty() {
        DEPENDENCY_POLICY_HINT_READY.to_owned()
    } else {
        super::dependency_policy_needs(missing.join(", "))
    }
}

pub fn dependency_policy_advisory_summary(first: &str, more: usize) -> String {
    match more {
        0 => first.to_owned(),
        more => super::dependency_first_more(first, more),
    }
}

pub const DEPENDENCY_CHANGELOG_INCOMPLETE_ABOUT: &[::texts::Text] = &[
    super::DEPENDENCY_CHANGELOG_INCOMPLETE_ABOUT_0,
    super::DEPENDENCY_CHANGELOG_INCOMPLETE_ABOUT_1,
    super::DEPENDENCY_CHANGELOG_INCOMPLETE_ABOUT_2,
];

pub fn dependency_changelog_security(id: &str, severity: Option<&str>) -> String {
    match severity {
        Some(severity) => super::dependency_security_rated(id, severity),
        None => super::dependency_security_fixes(id),
    }
}

pub fn dependency_policy_until(date: &str, days: i64) -> String {
    super::dependency_until(date, days)
}

pub fn dependency_policy_extended(day: &str) -> String {
    super::dependency_extended_to(day)
}

pub fn dependency_policy_meta(set_by: &str, scope: &str) -> String {
    format!("{set_by} \u{b7} {scope}")
}

pub fn dependency_policy_duration(days: i64) -> String {
    format!("{days} d")
}
