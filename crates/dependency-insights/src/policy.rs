use std::cmp::Ordering;

use shared_errors::{Error, Result};
use shared_types::package_versions::{PackageVersion, python_version, release_version};
use shared_types::{
    DependencyPolicy, DependencyPolicyState, EXTEND_DAYS, Ecosystem, MAX_POLICY_HORIZON_DAYS,
    MAX_POLICY_REASON_BYTES, PolicyKind, PolicyScope, WAIVER_MAX_DAYS, waiver_cap,
};

const VERSION_UNREADABLE: &str = "dependency version cannot be read";
const REASON_REQUIRED: &str = "a dependency policy needs a reason";
const REASON_TOO_LONG: &str = "dependency policy reason exceeds its byte limit";
const TARGET_REQUIRED: &str = "a dependency policy needs a package and a version";
const EXPIRY_REQUIRED: &str = "this dependency policy needs a future expiry";
const EXPIRY_PAST: &str = "dependency policy expiry must be in the future";
const WAIVER_ADVISORY_REQUIRED: &str = "an advisory waiver names its advisory";
const WAIVER_ACKNOWLEDGEMENT_REQUIRED: &str = "an advisory waiver needs an acknowledgement";
const WAIVER_TOO_LONG: &str = "advisory waivers expire within 30 days";
const EXTEND_WITHOUT_EXPIRY: &str = "a policy without expiry cannot be extended";
const EXTEND_PAST_CAP: &str = "extension would pass the advisory waiver maximum";
const DAY_OVERFLOW: &str = "dependency policy day arithmetic overflowed";
const EXPIRY_TOO_FAR: &str = "dependency policy expiry is too far ahead";
const MANIFEST_SCOPE: &str = "manifest scope needs a manifest path and repository scope has none";
const EMPTY_GROUP: &str = "dependency policy group is empty";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusInput<'a> {
    pub ecosystem: Ecosystem,
    pub package: &'a str,
    pub manifest: Option<&'a str>,
    pub current: &'a str,
    pub latest: &'a str,
    pub release_day: Option<i64>,
    pub advisories: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate,
    Vulnerable { cooldown_bypassed: bool },
    Waived { expires_day: Option<i64> },
    Accepted { until_day: i64 },
    Cooling { days_left: Option<i64> },
    Deferred { days_left: Option<i64> },
    Skipped { version: String, expires_day: Option<i64> },
    Stayed { version: String, expires_day: Option<i64> },
    Outdated { lapsed: Option<PolicyKind> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskGroup {
    Vulnerable,
    MajorBehind,
    MinorBehind,
    Cooling,
    DeferredOrSkipped,
    EvaluationFailed,
    UpToDate,
    NoKnownProblem,
    Unassessed,
}

pub(crate) fn is_active(policy: &DependencyPolicy, today: i64) -> bool {
    policy.until_day.is_none_or(|until| until > today)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UpdateKind {
    Patch,
    Minor,
    Major,
}

pub fn parse_version(ecosystem: Ecosystem, text: &str) -> Result<PackageVersion> {
    ecosystem.version(text.trim_start_matches('v')).ok_or_else(|| invalid(VERSION_UNREADABLE))
}

pub fn comparable(left: &str, right: &str) -> Option<(PackageVersion, PackageVersion)> {
    let (left, right) = (left.trim_start_matches('v'), right.trim_start_matches('v'));
    let both = |parse: fn(&str) -> Option<PackageVersion>| parse(left).zip(parse(right));
    both(release_version).or_else(|| both(python_version))
}

fn breaking_key(version: &PackageVersion) -> (u64, u64, u64) {
    match (version.major, version.minor) {
        (0, 0) => (0, 0, version.patch),
        (0, minor) => (0, minor, 0),
        (major, _) => (major, 0, 0),
    }
}

pub fn compare_versions(left: &str, right: &str) -> Ordering {
    let readable = |text: &str| comparable(text, text).is_some();
    match comparable(left, right) {
        Some((first, second)) => first.cmp(&second),
        None => readable(left).cmp(&readable(right)),
    }
    .then_with(|| left.cmp(right))
}

pub fn update_kind(current: &PackageVersion, latest: &PackageVersion) -> UpdateKind {
    if breaking_key(latest) > breaking_key(current) {
        UpdateKind::Major
    } else if current.minor != latest.minor {
        UpdateKind::Minor
    } else {
        UpdateKind::Patch
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn overflow() -> Error {
    invalid(DAY_OVERFLOW)
}

fn days_between(later: i64, earlier: i64) -> Result<i64> {
    later.checked_sub(earlier).ok_or_else(overflow)
}

fn active_policy(
    mine: &[&DependencyPolicy],
    input: &StatusInput<'_>,
    today: i64,
) -> Result<Option<UpdateStatus>> {
    for policy in mine.iter().filter(|policy| is_active(policy, today)) {
        let status = match policy.kind {
            PolicyKind::Defer if policy.version == input.latest => {
                let days_left = match policy.until_day {
                    Some(until) => Some(days_between(until, today)?),
                    None => None,
                };
                UpdateStatus::Deferred { days_left }
            }
            PolicyKind::Skip if policy.version == input.latest => UpdateStatus::Skipped {
                version: policy.version.clone(),
                expires_day: policy.until_day,
            },
            PolicyKind::Stay => {
                let current = parse_version(input.ecosystem, input.current)?;
                let latest = parse_version(input.ecosystem, input.latest)?;
                if update_kind(&current, &latest) != UpdateKind::Major {
                    continue;
                }
                UpdateStatus::Stayed {
                    version: policy.version.clone(),
                    expires_day: policy.until_day,
                }
            }
            _ => continue,
        };
        return Ok(Some(status));
    }
    Ok(None)
}

fn waiver_for<'a>(
    mine: &[&'a DependencyPolicy],
    advisory: &str,
    today: i64,
) -> Option<&'a DependencyPolicy> {
    mine.iter().copied().find(|policy| {
        policy.kind == PolicyKind::Waiver
            && policy.head_kind != PolicyKind::Waiver
            && policy.advisory.as_deref() == Some(advisory)
            && is_active(policy, today)
    })
}

fn applies_to(policy: &DependencyPolicy, input: &StatusInput<'_>) -> bool {
    policy.ecosystem == input.ecosystem
        && input.ecosystem.same_package(&policy.package, input.package)
        && match policy.scope {
            PolicyScope::Repository => true,
            PolicyScope::Manifest => policy.manifest.as_deref() == input.manifest,
        }
}

fn accepted_risk(
    input: &StatusInput<'_>,
    state: &DependencyPolicyState,
    today: i64,
) -> UpdateStatus {
    let until: Option<Vec<Option<i64>>> = input
        .advisories
        .iter()
        .map(|advisory| {
            state
                .policies
                .iter()
                .find(|policy| {
                    policy.head_kind == PolicyKind::Waiver
                        && policy.version == input.current
                        && policy.advisory.as_ref() == Some(advisory)
                        && applies_to(policy, input)
                        && is_active(policy, today)
                })
                .map(|policy| policy.until_day)
        })
        .collect();
    match until.and_then(|days| days.into_iter().flatten().min()) {
        Some(until_day) => UpdateStatus::Accepted { until_day },
        None => UpdateStatus::UpToDate,
    }
}

pub fn evaluate(
    input: &StatusInput<'_>,
    state: &DependencyPolicyState,
    today: i64,
) -> Result<UpdateStatus> {
    if input.current == input.latest {
        return Ok(accepted_risk(input, state, today));
    }
    let mine: Vec<&DependencyPolicy> =
        state.policies.iter().filter(|policy| applies_to(policy, input)).collect();
    let waivers: Vec<Option<&DependencyPolicy>> =
        input.advisories.iter().map(|advisory| waiver_for(&mine, advisory, today)).collect();
    let unwaived = waivers.iter().any(Option::is_none);
    let cooldown = &state.cooldown;
    let left = match input.release_day {
        Some(release) => i64::from(cooldown.days_for(input.ecosystem))
            .checked_sub(days_between(today, release)?)
            .ok_or_else(overflow)?,
        None => 0,
    };
    if unwaived && (cooldown.security_bypass || left <= 0) {
        return Ok(UpdateStatus::Vulnerable {
            cooldown_bypassed: cooldown.security_bypass && left > 0,
        });
    }
    if let Some(status) = active_policy(&mine, input, today)? {
        return Ok(status);
    }
    if !waivers.is_empty() && !unwaived {
        let expires_day = waivers.iter().flatten().filter_map(|policy| policy.until_day).min();
        return Ok(UpdateStatus::Waived { expires_day });
    }
    if left > 0 {
        return Ok(UpdateStatus::Cooling { days_left: Some(left) });
    }
    if input.ecosystem == Ecosystem::Npm
        && input.release_day.is_none()
        && cooldown.days_for(input.ecosystem) > 0
    {
        return Ok(UpdateStatus::Cooling { days_left: None });
    }
    let lapsed = mine
        .iter()
        .find(|policy| {
            matches!(policy.kind, PolicyKind::Defer | PolicyKind::Skip)
                && policy.version == input.latest
                && !is_active(policy, today)
        })
        .map(|policy| policy.kind);
    Ok(UpdateStatus::Outdated { lapsed })
}

pub fn risk_group(status: &UpdateStatus, update: Option<UpdateKind>) -> RiskGroup {
    match status {
        UpdateStatus::UpToDate => RiskGroup::UpToDate,
        UpdateStatus::Vulnerable { .. } => RiskGroup::Vulnerable,
        UpdateStatus::Cooling { .. } => RiskGroup::Cooling,
        UpdateStatus::Deferred { .. }
        | UpdateStatus::Skipped { .. }
        | UpdateStatus::Stayed { .. }
        | UpdateStatus::Waived { .. }
        | UpdateStatus::Accepted { .. } => RiskGroup::DeferredOrSkipped,
        UpdateStatus::Outdated { .. } if update == Some(UpdateKind::Major) => {
            RiskGroup::MajorBehind
        }
        UpdateStatus::Outdated { .. } => RiskGroup::MinorBehind,
    }
}

pub fn validate_policy(policy: &DependencyPolicy, acknowledged: bool, today: i64) -> Result<()> {
    if policy.reason.trim().is_empty() {
        return Err(invalid(REASON_REQUIRED));
    }
    if policy.reason.len() > MAX_POLICY_REASON_BYTES {
        return Err(invalid(REASON_TOO_LONG));
    }
    if policy.package.trim().is_empty() || policy.version.trim().is_empty() {
        return Err(invalid(TARGET_REQUIRED));
    }
    let manifest_valid = match policy.scope {
        PolicyScope::Repository => policy.manifest.is_none(),
        PolicyScope::Manifest => policy.manifest.as_deref().is_some_and(|m| !m.trim().is_empty()),
    };
    if !manifest_valid {
        return Err(invalid(MANIFEST_SCOPE));
    }
    let until_required = matches!(policy.kind, PolicyKind::Defer | PolicyKind::Waiver);
    let horizon = match policy.until_day {
        None if until_required => return Err(invalid(EXPIRY_REQUIRED)),
        Some(until) => Some(days_between(until, today)?),
        None => None,
    };
    match horizon {
        Some(days) if days <= 0 => return Err(invalid(EXPIRY_PAST)),
        Some(days) if days > MAX_POLICY_HORIZON_DAYS => return Err(invalid(EXPIRY_TOO_FAR)),
        _ => {}
    }
    if policy.kind == PolicyKind::Waiver {
        if policy.advisory.as_deref().is_none_or(|advisory| advisory.trim().is_empty()) {
            return Err(invalid(WAIVER_ADVISORY_REQUIRED));
        }
        if !acknowledged {
            return Err(invalid(WAIVER_ACKNOWLEDGEMENT_REQUIRED));
        }
        if horizon.is_some_and(|days| days > WAIVER_MAX_DAYS) {
            return Err(invalid(WAIVER_TOO_LONG));
        }
    }
    Ok(())
}

pub fn extended_until(group: &[&DependencyPolicy], today: i64) -> Result<i64> {
    let Some(until) = group.iter().find_map(|policy| policy.until_day) else {
        let reason = if group.is_empty() { EMPTY_GROUP } else { EXTEND_WITHOUT_EXPIRY };
        return Err(invalid(reason));
    };
    let extended = until.max(today).checked_add(EXTEND_DAYS).ok_or_else(overflow)?;
    if days_between(extended, today)? > MAX_POLICY_HORIZON_DAYS {
        return Err(invalid(EXPIRY_TOO_FAR));
    }
    let cap = waiver_cap(group.iter().copied());
    if cap.is_some_and(|cap| extended > cap) {
        return Err(invalid(EXTEND_PAST_CAP));
    }
    Ok(extended)
}
