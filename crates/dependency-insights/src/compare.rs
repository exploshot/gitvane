use std::collections::{BTreeMap, BTreeSet};

use shared_errors::Result;
use shared_types::dependency_insights::*;

use crate::matcher::{bundle_provenance, identifier_groups, invalid, validate_provenance};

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

pub fn compare_dependencies(
    base: &[DependencyInsight],
    head: &[DependencyInsight],
) -> Result<DependencyComparison> {
    let base_provenance = bundle_provenance(base)?;
    let head_provenance = bundle_provenance(head)?;
    let base_groups = group(base);
    let head_groups = group(head);
    let mut result = DependencyComparison {
        base_provenance,
        head_provenance,
        introduced: Vec::new(),
        fixed: Vec::new(),
        unchanged: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
        incomparable: Vec::new(),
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
        if left.is_none() {
            result.added.push(first.identity.clone());
        }
        if right.is_none() {
            result.removed.push(first.identity.clone());
        }
        let mut valid = !mismatched.contains(&first.identity.ecosystem);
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
        match (in_base, in_head) {
            (true, true) => result.unchanged.push(identifier),
            (false, true) => result.introduced.push(identifier),
            (true, false)
                if !incomparable_identifiers
                    .iter()
                    .any(|candidate| identifier.matches(candidate)) =>
            {
                result.fixed.push(identifier)
            }
            (true, false) => {}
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
    if row.identity.source != PackageSource::Registry
        || row.resolution_state != ResolutionState::Resolved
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
        || semver::Version::parse(&resolved.version).is_err()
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

pub fn retain_common(
    base: &[DependencyInsight],
    head: &[DependencyInsight],
) -> (Vec<DependencyInsight>, Vec<DependencyInsight>) {
    let keys = |rows: &[DependencyInsight]| -> BTreeSet<IdentityKey> {
        rows.iter().map(|row| identity_key(&row.identity)).collect()
    };
    let (base_keys, head_keys) = (keys(base), keys(head));
    let keep = |rows: &[DependencyInsight],
                other: &BTreeSet<IdentityKey>|
     -> Vec<DependencyInsight> {
        rows.iter().filter(|row| other.contains(&identity_key(&row.identity))).cloned().collect()
    };
    (keep(base, &head_keys), keep(head, &base_keys))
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
