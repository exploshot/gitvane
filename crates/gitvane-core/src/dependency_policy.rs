use std::path::Path;

pub use dependency_insights::policy::{RiskGroup, StatusInput, UpdateStatus, evaluate, risk_group};
use dependency_insights::policy::{extended_until, validate_policy};
use shared_errors::{Error, Result};
use shared_types::{
    DependencyCooldown, DependencyPolicy, DependencyPolicyDraft, DependencyPolicyState, PolicyKind,
};
use store::{SqlStore, get_dependency_policy_state, update_dependency_policy_state};
use workspace_runtime::repository_settings::identity;

use crate::dependency_local::now_millis;

const UNKNOWN_POLICY: &str = "no dependency policy with that id";
const WAIVER_DRAFT_REQUIRED: &str = "advisory waivers are saved through their policy";
const GROUP_SEPARATOR: &str = ":";
const MILLIS_PER_DAY: i64 = 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicySnapshot {
    pub state: DependencyPolicyState,
    pub today: i64,
}

pub fn snapshot(store: &SqlStore, common_directory: &Path) -> Result<PolicySnapshot> {
    Ok(PolicySnapshot {
        state: read(store, common_directory)?,
        today: now_millis()?.div_euclid(MILLIS_PER_DAY),
    })
}

fn head_of(draft: &DependencyPolicyDraft, group: &str, today: i64) -> DependencyPolicy {
    DependencyPolicy {
        id: group.to_owned(),
        group: group.to_owned(),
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
                id: format!("{}{GROUP_SEPARATOR}{advisory}", head.group),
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

fn group_id(draft: &DependencyPolicyDraft) -> Result<String> {
    let kind = serde_json::to_string(&draft.kind)
        .map_err(|source| Error::Validation { reason: source.to_string() })?;
    let mut parts = vec![kind.trim_matches('"'), draft.ecosystem.name(), draft.package.as_str()];
    parts.extend(draft.manifest.as_deref());
    Ok(parts.join(GROUP_SEPARATOR))
}

fn build(draft: &DependencyPolicyDraft, group: &str, today: i64) -> Result<Vec<DependencyPolicy>> {
    if draft.kind == PolicyKind::Waiver {
        return Err(Error::Validation { reason: WAIVER_DRAFT_REQUIRED.to_owned() });
    }
    let head = head_of(draft, group, today);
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
    let group = group_id(draft)?;
    let records = build(draft, &group, today)?;
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        state.policies.retain(|policy| policy.group != group);
        state.policies.extend(records.iter().cloned());
        Ok(())
    })
}

pub fn remove(store: &SqlStore, common_directory: &Path, policy_id: &str) -> Result<()> {
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        let group = group_of(state, policy_id)?;
        state.policies.retain(|policy| policy.group != group);
        Ok(())
    })
}

pub fn extend(
    store: &SqlStore,
    common_directory: &Path,
    policy_id: &str,
    today: i64,
) -> Result<i64> {
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        let group = group_of(state, policy_id)?;
        let members: Vec<&DependencyPolicy> =
            state.policies.iter().filter(|policy| policy.group == group).collect();
        let until = extended_until(&members, today)?;
        for policy in state.policies.iter_mut().filter(|policy| policy.group == group) {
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
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        state.cooldown = cooldown;
        Ok(())
    })
}

pub fn sweep_expired(store: &SqlStore, common_directory: &Path, today: i64) -> Result<usize> {
    update_dependency_policy_state(store, identity(common_directory)?, |state| {
        let before = state.policies.len();
        state.policies.retain(|policy| {
            policy.kind != PolicyKind::Waiver || policy.until_day.is_none_or(|until| until > today)
        });
        Ok(before - state.policies.len())
    })
}

fn group_of(state: &DependencyPolicyState, policy_id: &str) -> Result<String> {
    state
        .policies
        .iter()
        .find(|policy| policy.id == policy_id)
        .map(|policy| policy.group.clone())
        .ok_or_else(|| Error::Validation { reason: UNKNOWN_POLICY.to_owned() })
}
