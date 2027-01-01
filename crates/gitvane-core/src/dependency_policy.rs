use std::cmp::Ordering;
use std::path::Path;

pub use dependency_insights::bump::{admits_bump_target, is_wanted_update};
pub use dependency_insights::matcher::{clears_advisory, first_clear_version};
pub use dependency_insights::policy::{RiskGroup, UpdateKind, UpdateStatus, compare_versions};
use dependency_insights::policy::{comparable, extended_until, update_kind, validate_policy};
pub use dependency_insights::tree::manifest_packages;
use shared_errors::{DependencyInsightsRejection, Error, Result};
pub use shared_types::advisory_severity::{SeverityBand, band as severity_band};
use shared_types::{
    COOLDOWN_MAX_DAYS, DependencyCooldown, DependencyPolicy, DependencyPolicyDraft,
    DependencyPolicyState, PolicyGroup, PolicyKind,
};
use store::{SqlStore, get_dependency_policy_state, update_dependency_policy_state};
use workspace_runtime::repository_settings::identity;

const UNKNOWN_POLICY: &str = "no dependency policy in that group";
const ACCEPTED_ADVISORY_REQUIRED: &str = "an accepted risk names its advisories";
pub(crate) const MILLIS_PER_DAY: i64 = 86_400_000;

fn head_of(draft: &DependencyPolicyDraft, today: i64) -> DependencyPolicy {
    DependencyPolicy {
        head_kind: draft.kind,
        kind: draft.kind,
        ecosystem: draft.ecosystem,
        package: draft.package.clone(),
        manifest: draft.manifest.clone(),
        version: draft.version.clone(),
        until_day: draft.until_day,
        reason: draft.reason.clone(),
        scope: draft.scope,
        set_by: draft.set_by.clone(),
        set_at_day: today,
        next_version: draft.next_version.clone(),
        advisory: None,
    }
}

fn waivers_of(
    draft: &DependencyPolicyDraft,
    head: &DependencyPolicy,
) -> Result<Vec<DependencyPolicy>> {
    let Some(waiver) = &draft.waiver else { return Ok(Vec::new()) };
    waiver
        .advisories
        .iter()
        .map(|advisory| {
            let policy = DependencyPolicy {
                kind: PolicyKind::Waiver,
                reason: waiver.reason.clone(),
                next_version: None,
                advisory: Some(advisory.clone()),
                ..head.clone()
            };
            validate_policy(&policy, waiver.acknowledged, head.set_at_day)?;
            Ok(policy)
        })
        .collect()
}

fn build(draft: &DependencyPolicyDraft, today: i64) -> Result<Vec<DependencyPolicy>> {
    let head = head_of(draft, today);
    if draft.kind == PolicyKind::Waiver {
        let accepted = waivers_of(draft, &head)?;
        if accepted.is_empty() {
            return Err(Error::Validation { reason: ACCEPTED_ADVISORY_REQUIRED.to_owned() });
        }
        return Ok(accepted);
    }
    validate_policy(&head, true, today)?;
    let waivers = waivers_of(draft, &head)?;
    Ok([vec![head], waivers].concat())
}

pub fn read(store: &SqlStore, common_directory: &Path) -> Result<DependencyPolicyState> {
    get_dependency_policy_state(store, identity(common_directory)?)
}

pub fn save(
    store: &SqlStore,
    common_directory: &Path,
    draft: &DependencyPolicyDraft,
    today: i64,
) -> Result<()> {
    let group = draft.group();
    let records = build(draft, today)?;
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        state.policies.retain(|policy| !policy.in_group(&group));
        state.policies.extend(records.iter().cloned());
        Ok(())
    })
}

pub fn remove(store: &SqlStore, common_directory: &Path, group: &PolicyGroup) -> Result<()> {
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        ensure_group(state, group)?;
        state.policies.retain(|policy| !policy.in_group(group));
        Ok(())
    })
}

pub fn extend(
    store: &SqlStore,
    common_directory: &Path,
    group: &PolicyGroup,
    today: i64,
) -> Result<i64> {
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        ensure_group(state, group)?;
        let members: Vec<&DependencyPolicy> =
            state.policies.iter().filter(|policy| policy.in_group(group)).collect();
        let until = extended_until(&members, today)?;
        for policy in state.policies.iter_mut().filter(|policy| policy.in_group(group)) {
            policy.until_day = Some(until);
        }
        Ok(until)
    })
}

pub fn set_cooldown(
    store: &SqlStore,
    common_directory: &Path,
    cooldown: DependencyCooldown,
) -> Result<()> {
    if !cooldown.is_valid() {
        return Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::CooldownOutOfRange {
                days: cooldown.largest_days(),
                maximum: COOLDOWN_MAX_DAYS,
            },
        });
    }
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        state.cooldown = cooldown;
        Ok(())
    })
}

#[derive(Debug)]
pub enum PolicyChange {
    Save(DependencyPolicyDraft),
    Remove(PolicyGroup),
    Extend(PolicyGroup),
    Cooldown(DependencyCooldown),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyOutcome {
    Saved,
    Removed,
    Extended(i64),
    CooldownSaved,
}

pub fn apply(
    store: &SqlStore,
    common_directory: &Path,
    change: PolicyChange,
    today: i64,
) -> Result<PolicyOutcome> {
    match change {
        PolicyChange::Save(draft) => {
            save(store, common_directory, &draft, today).map(|()| PolicyOutcome::Saved)
        }
        PolicyChange::Remove(group) => {
            remove(store, common_directory, &group).map(|()| PolicyOutcome::Removed)
        }
        PolicyChange::Extend(group) => {
            extend(store, common_directory, &group, today).map(PolicyOutcome::Extended)
        }
        PolicyChange::Cooldown(cooldown) => {
            set_cooldown(store, common_directory, cooldown).map(|()| PolicyOutcome::CooldownSaved)
        }
    }
}

fn ensure_group(state: &DependencyPolicyState, group: &PolicyGroup) -> Result<()> {
    if state.policies.iter().any(|policy| policy.in_group(group)) {
        Ok(())
    } else {
        Err(Error::Validation { reason: UNKNOWN_POLICY.to_owned() })
    }
}

pub fn change_update_kind(from: &str, to: &str) -> Option<UpdateKind> {
    let (from, to) = comparable(from, to)?;
    match from.cmp(&to) {
        Ordering::Less => Some(update_kind(&from, &to)),
        Ordering::Greater => Some(update_kind(&to, &from)),
        Ordering::Equal => None,
    }
}
