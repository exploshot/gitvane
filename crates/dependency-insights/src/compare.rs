use std::collections::{BTreeMap, BTreeSet};

use shared_errors::Result;
use shared_types::dependency_insights::*;

use crate::matcher::{
    bundle_provenance, identifier_groups, invalid, names_public_package, validate_provenance,
    version_known,
};

const INVALID_COMPARISON: &str = "comparison evidence is inconsistent or exceeds its bound";
pub(crate) type IdentityKey = (Ecosystem, String, Option<String>, PackageSource, String, String);
type DependencyRows<'a> = BTreeMap<IdentityKey, Vec<&'a DependencyInsight>>;

pub struct OrderedFindingKeys<T: Ord> {
    keys: BTreeSet<T>,
}

impl<T: Ord> Default for OrderedFindingKeys<T> {
    fn default() -> Self {
        Self { keys: BTreeSet::new() }
    }
}

impl<T: Ord> OrderedFindingKeys<T> {
    pub fn contains(&self, value: &T) -> bool {
        self.keys.contains(value)
    }

    pub fn insert(&mut self, value: T) {
        self.keys.insert(value);
    }
}

pub fn withhold_unread<T>(
    items: &mut Vec<T>,
    identity: impl Fn(&T) -> &DependencyIdentity,
    other: &[DependencyInsight],
    notices: &[DependencyNotice],
) {
    let unread: BTreeSet<&str> =
        notices.iter().filter_map(DependencyNotice::skipped_file).collect();
    let kept: BTreeSet<IdentityKey> = other.iter().map(|row| identity_key(&row.identity)).collect();
    items.retain(|item| {
        let identity = identity(item);
        !unread.contains(identity.manifest_path.as_str()) || kept.contains(&identity_key(identity))
    });
}

pub fn compare_dependencies_with(
    base: &[DependencyInsight],
    head: &[DependencyInsight],
    incomplete: Option<DependencyReadLimit>,
) -> Result<DependencyComparison> {
    let base_provenance = bundle_provenance(base)?;
    let head_provenance = bundle_provenance(head)?;
    let base_groups = group(base);
    let head_groups = group(head);
    let partial = incomplete.is_some();
    let mut result = DependencyComparison {
        base_provenance,
        head_provenance,
        introduced: Vec::new(),
        fixed: Vec::new(),
        unchanged: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
        incomparable: Vec::new(),
        incomplete,
    };
    let keys: BTreeSet<_> = base_groups.keys().chain(head_groups.keys()).collect();
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut incomparable_identifiers = BTreeSet::new();
    let mut before_keys = OrderedFindingKeys::default();
    let mut after_keys = OrderedFindingKeys::default();
    let mut revisions = BTreeMap::new();
    let mut mismatched = BTreeSet::new();
    for row in base.iter().chain(head) {
        if comparable(row)? {
            match revisions.get(&row.identity.ecosystem) {
                Some(provenance) if *provenance != &row.provenance => {
                    mismatched.insert(row.identity.ecosystem);
                }
                Some(_) => {}
                None => {
                    revisions.insert(row.identity.ecosystem, &row.provenance);
                }
            }
        }
    }
    for key in keys {
        let left = base_groups.get(key);
        let right = head_groups.get(key);
        let rows: Vec<_> =
            left.into_iter().flatten().chain(right.into_iter().flatten()).copied().collect();
        let first = rows.first().copied().ok_or_else(|| invalid(INVALID_COMPARISON))?;
        let one_sided = left.is_none() || right.is_none();
        if left.is_none() && !partial {
            result.added.push(first.identity.clone());
        }
        if right.is_none() && !partial {
            result.removed.push(first.identity.clone());
        }
        let mut valid = !(partial && one_sided) && !mismatched.contains(&first.identity.ecosystem);
        for row in &rows {
            valid &= comparable(row)?;
        }
        if !valid {
            result.incomparable.push(first.identity.clone());
            for row in &rows {
                for finding in row.findings.iter().filter(|finding| !finding.withdrawn) {
                    incomparable_identifiers.insert(finding.identifier.primary.clone());
                    incomparable_identifiers.extend(finding.identifier.aliases.iter().cloned());
                }
            }
            continue;
        }
        for row in left.into_iter().flatten() {
            extend_findings(&mut before, &mut before_keys, &row.findings)?;
        }
        for row in right.into_iter().flatten() {
            extend_findings(&mut after, &mut after_keys, &row.findings)?;
        }
    }
    let mut findings = before.clone();
    extend_findings(&mut findings, &mut before_keys, &after)?;
    for identifier in identifier_groups(&findings)? {
        let in_base = before.iter().any(|finding| identifier.matches(&finding.identifier.primary));
        let in_head = after.iter().any(|finding| identifier.matches(&finding.identifier.primary));
        let unresolved =
            incomparable_identifiers.iter().any(|candidate| identifier.matches(candidate));
        match (in_base, in_head) {
            (true, true) => result.unchanged.push(identifier),
            (false, true) if !(partial && unresolved) => result.introduced.push(identifier),
            (true, false) if !unresolved => result.fixed.push(identifier),
            (false, true) | (true, false) => {}
            (false, false) => return Err(invalid(INVALID_COMPARISON)),
        }
    }
    Ok(result)
}

fn extend_findings(
    target: &mut Vec<AdvisoryFinding>,
    keys: &mut OrderedFindingKeys<AdvisoryFinding>,
    findings: &[AdvisoryFinding],
) -> Result<()> {
    if findings.len() > MAX_ADVISORY_FINDINGS {
        return Err(invalid(INVALID_COMPARISON));
    }
    for finding in findings {
        if !finding.withdrawn && !keys.contains(finding) {
            if target.len() >= MAX_ADVISORY_FINDINGS {
                return Err(invalid(INVALID_COMPARISON));
            }
            keys.insert(finding.clone());
            target.push(finding.clone());
        }
    }
    Ok(())
}

fn comparable(row: &DependencyInsight) -> Result<bool> {
    if !names_public_package(row)
        || !version_known(row)
        || row.provenance.freshness != AdvisoryFreshness::Fresh
        || !matches!(
            row.status,
            DependencyInsightStatus::Clear | DependencyInsightStatus::Vulnerable
        )
    {
        return Ok(false);
    }
    validate_provenance(&row.provenance)?;
    let Some(resolved) = &row.resolved else { return Ok(false) };
    if resolved.version.len() > MAX_DEPENDENCY_VERSION_BYTES
        || row.identity.ecosystem.version(&resolved.version).is_none()
    {
        return Ok(false);
    }
    let active = row.findings.iter().any(|finding| !finding.withdrawn);
    Ok(match row.status {
        DependencyInsightStatus::Clear => !active,
        DependencyInsightStatus::Vulnerable => active,
        _ => false,
    })
}

fn group(rows: &[DependencyInsight]) -> DependencyRows<'_> {
    let mut groups: DependencyRows<'_> = BTreeMap::new();
    for row in rows {
        groups.entry(identity_key(&row.identity)).or_default().push(row);
    }
    groups
}

pub fn same_package(left: &DependencyInsight, right: &DependencyInsight) -> bool {
    identity_key(&left.identity) == identity_key(&right.identity)
        && left.declared.section == right.declared.section
}

pub(crate) fn identity_key(identity: &DependencyIdentity) -> IdentityKey {
    (
        identity.ecosystem,
        identity.name.clone(),
        identity.alias_of.clone(),
        identity.source,
        identity.manifest_path.clone(),
        identity.workspace_root.clone(),
    )
}
