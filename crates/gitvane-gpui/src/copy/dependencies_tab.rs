use super::{DEPENDENCY_RELEASES_FAILED, DEPENDENCY_TAG_OTHER, DEPENDENCY_USAGES_TITLE};

use crate::symbols::{DEPENDENCY_CELL_EMPTY, DEPENDENCY_PURL_AT};
pub const DEPENDENCY_REVISION_HEAD: &str = "HEAD";
pub fn dependency_cooldown_days(days: u32) -> String {
    format!("{days} d")
}

pub fn dependency_introduced_chip(label: impl std::fmt::Display) -> String {
    format!("+{label}")
}

pub fn dependency_fixed_chip(label: impl std::fmt::Display) -> String {
    format!("\u{2212}{label}")
}

pub fn dependency_version_span(from: Option<&str>, to: Option<&str>) -> String {
    let side =
        |version: Option<&str>| version.map_or(DEPENDENCY_CELL_EMPTY, |version| version).to_owned();
    format!("{} \u{2192} {}", side(from), side(to))
}

pub fn dependency_manifest_section(manifest: &str, section: &str) -> String {
    format!("{manifest} · {section}")
}

pub fn dependency_delta_count(label: &str, count: usize) -> String {
    format!("{count} {label}")
}

pub fn dependency_release_batch_failed(batch: (usize, usize)) -> String {
    super::dependency_release_batch(DEPENDENCY_RELEASES_FAILED, batch.0, batch.1)
}

pub fn dependency_releases_failed(batch: (usize, usize), failed: usize, unstable: usize) -> String {
    super::dependency_releases_summary(
        dependency_release_batch_failed(batch),
        super::dependency_lookups_failed(failed),
        unstable,
    )
}

pub fn dependency_origin_found(oid: &str, summary: &str, truncated: bool) -> String {
    if truncated {
        super::dependency_origin_before(oid, summary)
    } else {
        format!("{oid} {summary}")
    }
}

pub fn dependency_data_manifests(count: usize) -> String {
    super::dependency_manifest_count(count)
}

pub fn dependency_config_written(count: usize) -> String {
    super::dependency_config_wrote(count)
}

pub fn dependency_column_name(label: &str, ascending: Option<bool>) -> String {
    match ascending {
        Some(true) => super::dependency_sorted_ascending(label),
        Some(false) => super::dependency_sorted_descending(label),
        None => super::dependency_sort_by(label),
    }
}

pub const DEPENDENCY_AGE_MONTH_DAYS: i64 = 30;
pub const DEPENDENCY_AGE_MONTHS_FROM_DAYS: i64 = 60;

pub fn dependency_age(days: i64) -> String {
    if days < DEPENDENCY_AGE_MONTHS_FROM_DAYS {
        super::dependency_age_days(days)
    } else {
        super::dependency_age_months(
            (days + DEPENDENCY_AGE_MONTH_DAYS / 2) / DEPENDENCY_AGE_MONTH_DAYS,
        )
    }
}

pub fn dependency_age_ago(days: i64) -> String {
    super::dependency_age_before(dependency_age(days))
}

pub fn dependency_severity_count(label: &str, count: usize) -> String {
    format!("{label} {count}")
}

pub fn dependency_status_with_days(label: &str, days: &str) -> String {
    format!("{label} \u{b7} {days}")
}

pub fn dependency_package_url(ecosystem: &str, name: &str, version: &str) -> String {
    if ecosystem == DEPENDENCY_TAG_OTHER {
        return match shared_types::dependency_insights::known_version(version) {
            Some(version) => format!("pkg:{name}@{version}"),
            None => format!("pkg:{name}"),
        };
    }
    let path = name.replacen('@', DEPENDENCY_PURL_AT, 1).replacen(':', "/", 1);
    format!("pkg:{ecosystem}/{path}@{version}")
}

pub fn dependency_notice_line(notice: &shared_types::DependencyNotice) -> String {
    match notice {
        shared_types::DependencyNotice::AmbiguousLockfiles { manifest, lockfiles } => {
            super::dependency_lockfiles_competing(manifest, lockfiles.join(", "))
        }
        shared_types::DependencyNotice::UnreadableLockfile { manifest, lockfile, detail } => {
            super::dependency_lockfile_unreadable(manifest, lockfile, detail)
        }
        shared_types::DependencyNotice::UnreadableManifest { manifest, detail } => {
            super::dependency_manifest_skipped(manifest, detail)
        }
        shared_types::DependencyNotice::UnreadableLicenseRules { detail } => {
            super::dependency_licence_rules_detail(detail)
        }
        shared_types::DependencyNotice::UnreadableLicenses { packages, detail } => {
            super::dependency_registry_licenses(packages, detail)
        }
    }
}

pub fn dependency_declared_line(path: &str, line: u32) -> String {
    format!("{path}:{line}")
}

pub fn dependency_usages_heading(count: usize) -> String {
    format!("{DEPENDENCY_USAGES_TITLE} {count}")
}

pub fn dependency_fix_range(from: &str, to: &str) -> String {
    format!("{from} \u{2192} {to}")
}
