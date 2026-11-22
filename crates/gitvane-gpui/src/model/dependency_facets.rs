use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};

use shared_types::{
    DependencyIdentity, DependencyNode, DependencyPolicy, DependencyRelation, Ecosystem,
    PolicyKind, PolicyScope,
};

use super::dependency_compare::DeltaKind;
use super::dependency_insights::{NodeFacts, ecosystem_label};
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PackageId(u64);

impl PackageId {
    pub fn of(identity: &DependencyIdentity) -> Self {
        let mut hasher = DefaultHasher::new();
        (
            identity.ecosystem,
            &identity.manifest_path,
            &identity.name,
            &identity.alias_of,
            &identity.version,
        )
            .hash(&mut hasher);
        Self(hasher.finish())
    }
}

impl fmt::Display for PackageId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:016x}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacetGroup {
    Change,
    Status,
    Ecosystem,
    Manifest,
    Relation,
}

pub const FACET_GROUPS: [FacetGroup; 4] =
    [FacetGroup::Status, FacetGroup::Ecosystem, FacetGroup::Manifest, FacetGroup::Relation];

impl FacetGroup {
    pub fn title(self) -> &'static str {
        match self {
            Self::Change => copy::DEPENDENCY_COLUMN_CHANGE,
            Self::Status => copy::DEPENDENCY_FACET_STATUS,
            Self::Ecosystem => copy::DEPENDENCY_FACET_ECOSYSTEM,
            Self::Manifest => copy::DEPENDENCY_FACET_MANIFEST,
            Self::Relation => copy::DEPENDENCY_FACET_RELATION,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFacet {
    Vulnerable,
    Outdated,
    UpToDate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationFacet {
    Direct,
    Transitive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacetValue {
    Change(DeltaKind),
    Status(StatusFacet),
    Ecosystem(Ecosystem),
    Manifest(usize),
    Relation(RelationFacet),
}

impl FacetValue {
    pub fn group(self) -> FacetGroup {
        match self {
            Self::Change(_) => FacetGroup::Change,
            Self::Status(_) => FacetGroup::Status,
            Self::Ecosystem(_) => FacetGroup::Ecosystem,
            Self::Manifest(_) => FacetGroup::Manifest,
            Self::Relation(_) => FacetGroup::Relation,
        }
    }

    pub fn slug(self) -> String {
        format!("{self:?}")
            .chars()
            .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .collect()
    }

    fn matches(self, node: &DependencyNode, facts: &NodeFacts, manifests: &[String]) -> bool {
        match self {
            Self::Change(_) => false,
            Self::Status(StatusFacet::Vulnerable) => facts.vulnerable,
            Self::Status(StatusFacet::Outdated) => facts.outdated,
            Self::Status(StatusFacet::UpToDate) => facts.current && !facts.vulnerable,
            Self::Ecosystem(ecosystem) => node.identity.ecosystem == ecosystem,
            Self::Manifest(index) => manifests.get(index) == Some(&node.manifest),
            Self::Relation(RelationFacet::Direct) => {
                matches!(node.relation, DependencyRelation::Direct)
            }
            Self::Relation(RelationFacet::Transitive) => {
                matches!(node.relation, DependencyRelation::Transitive { .. })
            }
        }
    }
}

pub const CHIP_FACETS: [FacetValue; 3] = [
    FacetValue::Status(StatusFacet::Vulnerable),
    FacetValue::Status(StatusFacet::Outdated),
    FacetValue::Relation(RelationFacet::Direct),
];

pub(super) const STATUS_FACETS: [(StatusFacet, &str); 3] = [
    (StatusFacet::Vulnerable, copy::DEPENDENCY_FILTER_VULNERABLE),
    (StatusFacet::Outdated, copy::DEPENDENCY_FILTER_OUTDATED),
    (StatusFacet::UpToDate, copy::DEPENDENCY_FACET_UP_TO_DATE),
];
pub(super) const RELATION_FACETS: [(RelationFacet, &str); 2] = [
    (RelationFacet::Direct, copy::DEPENDENCY_FILTER_DIRECT),
    (RelationFacet::Transitive, copy::DEPENDENCY_FILTER_TRANSITIVE),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetRowView {
    pub value: FacetValue,
    pub label: String,
    pub count: usize,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetGroupView {
    pub group: FacetGroup,
    pub rows: Vec<FacetRowView>,
}

pub struct FacetFilter<'a> {
    pub selected: &'a [FacetValue],
    pub query: &'a str,
    pub manifests: &'a [String],
}

impl FacetFilter<'_> {
    pub fn passes(
        &self,
        node: &DependencyNode,
        facts: &NodeFacts,
        except: Option<FacetGroup>,
    ) -> bool {
        (self.query.is_empty() || facts.search.contains(self.query))
            && FACET_GROUPS.iter().filter(|group| Some(**group) != except).all(|group| {
                let mut chosen = self.selected.iter().filter(|value| value.group() == *group);
                chosen.clone().next().is_none()
                    || chosen.any(|value| value.matches(node, facts, self.manifests))
            })
    }

    pub fn groups(&self, nodes: &[DependencyNode], facts: &[NodeFacts]) -> Vec<FacetGroupView> {
        let mut ecosystems: Vec<Ecosystem> = Vec::new();
        for node in nodes {
            if !ecosystems.contains(&node.identity.ecosystem) {
                ecosystems.push(node.identity.ecosystem);
            }
        }
        FACET_GROUPS
            .into_iter()
            .map(|group| {
                let values: Vec<(FacetValue, String)> = match group {
                    FacetGroup::Change => Vec::new(),
                    FacetGroup::Status => STATUS_FACETS
                        .iter()
                        .map(|&(value, label)| (FacetValue::Status(value), label.to_owned()))
                        .collect(),
                    FacetGroup::Ecosystem => ecosystems
                        .iter()
                        .map(|&value| {
                            (FacetValue::Ecosystem(value), ecosystem_label(value).to_owned())
                        })
                        .collect(),
                    FacetGroup::Manifest => self
                        .manifests
                        .iter()
                        .enumerate()
                        .map(|(index, manifest)| (FacetValue::Manifest(index), manifest.clone()))
                        .collect(),
                    FacetGroup::Relation => RELATION_FACETS
                        .iter()
                        .map(|&(value, label)| (FacetValue::Relation(value), label.to_owned()))
                        .collect(),
                };
                let rows = values
                    .into_iter()
                    .map(|(value, label)| FacetRowView {
                        value,
                        label,
                        count: nodes
                            .iter()
                            .zip(facts)
                            .filter(|(node, facts)| {
                                value.matches(node, facts, self.manifests)
                                    && self.passes(node, facts, Some(group))
                            })
                            .count(),
                        selected: self.selected.contains(&value),
                    })
                    .collect();
                FacetGroupView { group, rows }
            })
            .collect()
    }
}

pub fn policy_applies(policy: &DependencyPolicy, node: &DependencyNode) -> bool {
    node.identity.ecosystem == policy.ecosystem
        && node.identity.name == policy.package
        && (policy.scope == PolicyScope::Repository
            || policy.manifest.as_deref() == Some(node.manifest.as_str()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyExpiry {
    DaysLeft(i64),
    Never,
    Expired,
}

impl PolicyExpiry {
    pub fn of(until_day: Option<i64>, today: i64) -> Self {
        match until_day {
            None => Self::Never,
            Some(until) if until > today => Self::DaysLeft(until - today),
            Some(_) => Self::Expired,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyPolicyView {
    pub kind: PolicyKind,
    pub label: String,
    pub expiry: PolicyExpiry,
    pub key: Option<PackageId>,
}

pub fn policy_views(
    policies: &[DependencyPolicy],
    today: i64,
    nodes: &[DependencyNode],
) -> Vec<DependencyPolicyView> {
    let mut ordered: Vec<&DependencyPolicy> = policies.iter().collect();
    ordered.sort_by_key(|policy| (policy.until_day.is_none(), policy.until_day, &policy.package));
    ordered
        .into_iter()
        .map(|policy| DependencyPolicyView {
            kind: policy.kind,
            label: copy::dependency_policy_label(&policy.package, &policy.version),
            expiry: PolicyExpiry::of(policy.until_day, today),
            key: nodes
                .iter()
                .find(|node| policy_applies(policy, node))
                .map(|node| PackageId::of(&node.identity)),
        })
        .collect()
}
