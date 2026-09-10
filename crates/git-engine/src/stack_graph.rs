use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, StackRejection};
use shared_types::{
    ObservedStackTip, StackDefinition, StackEntry, StackEntryOutcome, StackReconciliation,
};

use crate::validation::{local_branch_name_is_valid, validated_oid};

pub const STACK_MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, Default)]
pub struct CommitAncestry {
    parents: BTreeMap<String, Vec<String>>,
}

impl CommitAncestry {
    pub fn from_parents(parents: BTreeMap<String, Vec<String>>) -> Self {
        Self { parents }
    }

    pub fn is_ancestor(&self, candidate_oid: &str, descendant_oid: &str) -> bool {
        if candidate_oid == descendant_oid {
            return true;
        }
        let mut frontier: Vec<String> = vec![descendant_oid.to_string()];
        let mut visited: BTreeSet<String> = BTreeSet::new();
        while let Some(current) = frontier.pop() {
            if !visited.insert(current.clone()) {
                continue;
            }
            let Some(parents) = self.parents.get(&current) else {
                continue;
            };
            for parent in parents {
                if parent == candidate_oid {
                    return true;
                }
                frontier.push(parent.clone());
            }
        }
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedStack {
    entries: Vec<StackEntry>,
}

impl ValidatedStack {
    pub fn entries(&self) -> &[StackEntry] {
        &self.entries
    }
}

pub fn validate_stack(
    definition: &StackDefinition,
    ancestry: &CommitAncestry,
) -> Result<ValidatedStack, Error> {
    let entries = &definition.entries;
    if entries.len() > STACK_MAX_ENTRIES {
        return Err(rejected(StackRejection::TooManyEntries {
            count: entries.len(),
            max: STACK_MAX_ENTRIES,
        }));
    }

    let mut seen_names: BTreeSet<&str> = BTreeSet::new();
    for entry in entries {
        validated_branch_name(&entry.branch_name)?;
        validated_oid(&entry.base_oid)?;
        validated_oid(&entry.tip_oid)?;
        if !seen_names.insert(entry.branch_name.as_str()) {
            return Err(rejected(StackRejection::DuplicateBranchName {
                branch_name: entry.branch_name.clone(),
            }));
        }
    }

    for entry in entries {
        if let Some(base_branch) = &entry.base_branch {
            if !seen_names.contains(base_branch.as_str()) {
                return Err(rejected(StackRejection::DanglingBase {
                    branch_name: entry.branch_name.clone(),
                    base_branch: base_branch.clone(),
                }));
            }
        }
    }

    if let Some(cycle) = detect_cycle(entries) {
        return Err(rejected(StackRejection::CycleDetected { cycle }));
    }

    for entry in entries {
        if !ancestry.is_ancestor(&entry.base_oid, &entry.tip_oid) {
            return Err(rejected(StackRejection::BaseNotAncestorOfTip {
                branch_name: entry.branch_name.clone(),
                base_oid: entry.base_oid.clone(),
            }));
        }
    }

    Ok(ValidatedStack { entries: topological_order(entries) })
}

pub fn reconcile_stack(
    validated: &ValidatedStack,
    observed: &[ObservedStackTip],
) -> Result<Vec<StackReconciliation>, Error> {
    let observed_by_name: BTreeMap<&str, &ObservedStackTip> =
        observed.iter().map(|tip| (tip.branch_name.as_str(), tip)).collect();

    let mut reconciliations = Vec::with_capacity(validated.entries.len());
    for entry in &validated.entries {
        let observed_tip = observed_by_name.get(entry.branch_name.as_str()).ok_or_else(|| {
            rejected(StackRejection::ObservedTipMissing { branch_name: entry.branch_name.clone() })
        })?;
        let base_moved = entry.base_oid != observed_tip.current_base_oid;
        let tip_moved = entry.tip_oid != observed_tip.current_tip_oid;
        let outcome = match (base_moved, tip_moved) {
            (false, false) => StackEntryOutcome::InSync,
            (true, false) => StackEntryOutcome::BaseMoved,
            (false, true) => StackEntryOutcome::TipMovedExternally,
            (true, true) => StackEntryOutcome::BaseMovedAndTipMovedExternally,
        };
        reconciliations
            .push(StackReconciliation { branch_name: entry.branch_name.clone(), outcome });
    }
    Ok(reconciliations)
}

fn detect_cycle(entries: &[StackEntry]) -> Option<Vec<String>> {
    let base_of: BTreeMap<&str, Option<&str>> = entries
        .iter()
        .map(|entry| (entry.branch_name.as_str(), entry.base_branch.as_deref()))
        .collect();

    let mut resolved: BTreeSet<&str> = BTreeSet::new();
    for entry in entries {
        let start = entry.branch_name.as_str();
        if resolved.contains(start) {
            continue;
        }
        let mut path: Vec<&str> = Vec::new();
        let mut current = start;
        loop {
            if let Some(position) = path.iter().position(|node| *node == current) {
                let cycle: Vec<String> =
                    path[position..].iter().map(|node| node.to_string()).collect();
                return Some(cycle);
            }
            if resolved.contains(current) {
                break;
            }
            path.push(current);
            match base_of.get(current) {
                Some(Some(next)) => current = next,
                _ => break,
            }
        }
        for node in path {
            resolved.insert(node);
        }
    }
    None
}

fn topological_order(entries: &[StackEntry]) -> Vec<StackEntry> {
    let base_of: BTreeMap<&str, Option<&str>> = entries
        .iter()
        .map(|entry| (entry.branch_name.as_str(), entry.base_branch.as_deref()))
        .collect();

    let mut depth_cache: BTreeMap<String, usize> = BTreeMap::new();
    let mut keyed: Vec<(usize, StackEntry)> = entries
        .iter()
        .map(|entry| {
            let depth = depth_of(entry.branch_name.as_str(), &base_of, &mut depth_cache);
            (depth, entry.clone())
        })
        .collect();
    keyed.sort_by(|left, right| {
        left.0.cmp(&right.0).then_with(|| left.1.branch_name.cmp(&right.1.branch_name))
    });
    keyed.into_iter().map(|(_, entry)| entry).collect()
}

fn depth_of<'a>(
    node: &'a str,
    base_of: &BTreeMap<&'a str, Option<&'a str>>,
    cache: &mut BTreeMap<String, usize>,
) -> usize {
    if let Some(cached) = cache.get(node) {
        return *cached;
    }
    let depth = match base_of.get(node) {
        Some(Some(base)) => depth_of(base, base_of, cache) + 1,
        _ => 0,
    };
    cache.insert(node.to_string(), depth);
    depth
}

fn validated_branch_name(name: &str) -> Result<(), Error> {
    match local_branch_name_is_valid(name) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error::Validation { reason: format!("branch name '{name}' is invalid") }),
        Err(err) => Err(Error::Validation {
            reason: format!("branch name '{name}' could not be validated: {err}"),
        }),
    }
}

fn rejected(reason: StackRejection) -> Error {
    Error::Stack { reason }
}
