use shared_errors::{Error, Result};
use shared_types::{
    DependencyPolicy, DependencyPolicyState, EXTEND_DAYS, Ecosystem, MAX_POLICY_REASON_BYTES,
    PolicyKind, WAIVER_MAX_DAYS,
};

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
const EMPTY_GROUP: &str = "dependency policy group is empty";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusInput<'a> {
    pub ecosystem: Ecosystem,
    pub package: &'a str,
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
    Cooling { days_left: i64 },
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
    UpToDate,
}

fn is_active(policy: &DependencyPolicy, today: i64) -> bool {
    policy.until_day.is_none_or(|until| until > today)
}

fn major(version: &str) -> Option<u64> {
    let digits: String =
        version.trim_start_matches('v').chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn is_major_update(current: &str, latest: &str) -> bool {
    match (major(current), major(latest)) {
        (Some(current), Some(latest)) => latest > current,
        _ => false,
    }
}

fn active_policy(
    mine: &[&DependencyPolicy],
    input: &StatusInput<'_>,
    today: i64,
) -> Option<UpdateStatus> {
    mine.iter().filter(|policy| is_active(policy, today)).find_map(|policy| match policy.kind {
        PolicyKind::Defer if policy.version == input.latest => {
            Some(UpdateStatus::Deferred { days_left: policy.until_day.map(|until| until - today) })
        }
        PolicyKind::Skip if policy.version == input.latest => Some(UpdateStatus::Skipped {
            version: policy.version.clone(),
            expires_day: policy.until_day,
        }),
        PolicyKind::Stay if is_major_update(input.current, input.latest) => {
            Some(UpdateStatus::Stayed {
                version: policy.version.clone(),
                expires_day: policy.until_day,
            })
        }
        _ => None,
    })
}

fn waiver_for<'a>(
    mine: &[&'a DependencyPolicy],
    advisory: &str,
    today: i64,
) -> Option<&'a DependencyPolicy> {
    mine.iter().copied().find(|policy| {
        policy.kind == PolicyKind::Waiver
            && policy.advisory.as_deref() == Some(advisory)
            && is_active(policy, today)
    })
}

pub fn evaluate(
    input: &StatusInput<'_>,
    state: &DependencyPolicyState,
    today: i64,
) -> UpdateStatus {
    if input.current == input.latest {
        return UpdateStatus::UpToDate;
    }
    let mine: Vec<&DependencyPolicy> = state
        .policies
        .iter()
        .filter(|policy| policy.ecosystem == input.ecosystem && policy.package == input.package)
        .collect();
    if let Some(status) = active_policy(&mine, input, today) {
        return status;
    }
    let waivers: Vec<Option<&DependencyPolicy>> =
        input.advisories.iter().map(|advisory| waiver_for(&mine, advisory, today)).collect();
    let has_advisory = !waivers.is_empty();
    let unwaived = waivers.iter().any(Option::is_none);
    if has_advisory && !unwaived {
        let expires_day = waivers.iter().flatten().filter_map(|policy| policy.until_day).min();
        return UpdateStatus::Waived { expires_day };
    }
    let cooldown = &state.cooldown;
    let left = match input.release_day {
        Some(release) => i64::from(cooldown.days_for(input.ecosystem)) - (today - release),
        None => 0,
    };
    if unwaived && (cooldown.security_bypass || left <= 0) {
        return UpdateStatus::Vulnerable {
            cooldown_bypassed: cooldown.security_bypass && left > 0,
        };
    }
    if left > 0 {
        return UpdateStatus::Cooling { days_left: left };
    }
    let lapsed = mine
        .iter()
        .find(|policy| {
            matches!(policy.kind, PolicyKind::Defer | PolicyKind::Skip)
                && policy.version == input.latest
                && !is_active(policy, today)
        })
        .map(|policy| policy.kind);
    UpdateStatus::Outdated { lapsed }
}

pub fn risk_group(status: &UpdateStatus, current: &str, latest: &str) -> RiskGroup {
    match status {
        UpdateStatus::UpToDate => RiskGroup::UpToDate,
        UpdateStatus::Vulnerable { .. } => RiskGroup::Vulnerable,
        UpdateStatus::Cooling { .. } => RiskGroup::Cooling,
        UpdateStatus::Deferred { .. }
        | UpdateStatus::Skipped { .. }
        | UpdateStatus::Stayed { .. }
        | UpdateStatus::Waived { .. } => RiskGroup::DeferredOrSkipped,
        UpdateStatus::Outdated { .. } if is_major_update(current, latest) => RiskGroup::MajorBehind,
        UpdateStatus::Outdated { .. } => RiskGroup::MinorBehind,
    }
}

pub fn validate_policy(policy: &DependencyPolicy, acknowledged: bool, today: i64) -> Result<()> {
    let invalid = |reason: &str| Err(Error::Validation { reason: reason.to_owned() });
    if policy.reason.trim().is_empty() {
        return invalid(REASON_REQUIRED);
    }
    if policy.reason.len() > MAX_POLICY_REASON_BYTES {
        return invalid(REASON_TOO_LONG);
    }
    if policy.package.trim().is_empty() || policy.version.trim().is_empty() {
        return invalid(TARGET_REQUIRED);
    }
    let until_required = matches!(policy.kind, PolicyKind::Defer | PolicyKind::Waiver);
    match policy.until_day {
        None if until_required => return invalid(EXPIRY_REQUIRED),
        Some(until) if until <= today => return invalid(EXPIRY_PAST),
        _ => {}
    }
    if policy.kind == PolicyKind::Waiver {
        if policy.advisory.is_none() {
            return invalid(WAIVER_ADVISORY_REQUIRED);
        }
        if !acknowledged {
            return invalid(WAIVER_ACKNOWLEDGEMENT_REQUIRED);
        }
        if policy.until_day.is_some_and(|until| until - today > WAIVER_MAX_DAYS) {
            return invalid(WAIVER_TOO_LONG);
        }
    }
    Ok(())
}

pub fn extended_until(group: &[&DependencyPolicy], today: i64) -> Result<i64> {
    let invalid = |reason: &str| Err(Error::Validation { reason: reason.to_owned() });
    let Some(until) = group.iter().find_map(|policy| policy.until_day) else {
        return if group.is_empty() {
            invalid(EMPTY_GROUP)
        } else {
            invalid(EXTEND_WITHOUT_EXPIRY)
        };
    };
    let extended = until.max(today) + EXTEND_DAYS;
    let cap = group
        .iter()
        .filter(|policy| policy.kind == PolicyKind::Waiver)
        .map(|policy| policy.set_at_day + WAIVER_MAX_DAYS)
        .min();
    if cap.is_some_and(|cap| extended > cap) {
        return invalid(EXTEND_PAST_CAP);
    }
    Ok(extended)
}
