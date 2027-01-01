use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};

use gitvane_core::dependency_policy::{RiskGroup, UpdateKind, UpdateStatus, manifest_packages};
use shared_types::{
    DependencyDelta, DependencyIdentity, DependencyNode, DependencyPolicy, DependencyRelation,
    Ecosystem, PolicyKind, PolicyScope,
};

use super::dependency_compare::DeltaKind;
use super::dependency_insights::NodeFacts;
use crate::copy;
use crate::symbols;

const SLUG_SEPARATOR: &str = "-";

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

    pub fn of_delta(delta: &DependencyDelta) -> Self {
        let mut hasher = DefaultHasher::new();
        (Self::of(&delta.identity).0, &delta.section, &delta.from, &delta.to).hash(&mut hasher);
        Self(hasher.finish())
    }
}

impl fmt::Display for PackageId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:016x}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NeedGroup {
    Problem,
    Licence,
    Unmaintained,
    Update,
    NotChecked,
    Fine,
}

impl NeedGroup {
    pub fn of(risk: RiskGroup) -> Self {
        match risk {
            RiskGroup::Vulnerable => Self::Problem,
            RiskGroup::MajorBehind
            | RiskGroup::MinorBehind
            | RiskGroup::Cooling
            | RiskGroup::DeferredOrSkipped => Self::Update,
            RiskGroup::EvaluationFailed | RiskGroup::Unassessed => Self::NotChecked,
            RiskGroup::UpToDate | RiskGroup::NoKnownProblem => Self::Fine,
        }
    }

    pub fn is_problem(self) -> bool {
        matches!(self, Self::Problem | Self::Licence | Self::Unmaintained)
    }
}

#[derive(Debug, Default)]
pub(super) struct Packages {
    of: Vec<usize>,
    places: HashMap<usize, Vec<String>>,
    used_in: HashMap<usize, Vec<String>>,
}

impl Packages {
    pub(super) fn new(nodes: &[DependencyNode], manifests: &[String]) -> Self {
        let mut first = HashMap::new();
        let mut packages = Self::default();
        let named = |node: &DependencyNode| {
            let identity = &node.identity;
            let version = node.resolved_version.clone();
            (identity.ecosystem, identity.name.clone(), identity.alias_of.clone(), version)
        };
        for (key, node) in nodes.iter().enumerate() {
            let package = *first.entry(named(node)).or_insert(key);
            packages.of.push(package);
            packages.places.entry(package).or_default().push(node.manifest.clone());
        }
        for places in packages.places.values_mut() {
            places.sort();
            places.dedup();
        }
        for manifest in manifests {
            for node in manifest_packages(nodes, manifest) {
                if let Some(&package) = first.get(&named(node)) {
                    packages.used_in.entry(package).or_default().push(manifest.clone());
                }
            }
        }
        packages
    }

    pub(super) fn of(&self, key: usize) -> usize {
        self.of.get(key).map_or(key, |package| *package)
    }

    pub(super) fn places(&self, key: usize) -> &[String] {
        self.places.get(&self.of(key)).map_or(&[], Vec::as_slice)
    }

    pub(super) fn used_in(&self, key: usize) -> &[String] {
        self.used_in.get(&self.of(key)).map_or(&[], Vec::as_slice)
    }

    pub(super) fn count(&self) -> usize {
        self.places.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacetGroup {
    Change,
    Status,
    Update,
    Ecosystem,
    Manifest,
    Relation,
}

pub const DELTA_FACET_GROUPS: &[FacetGroup] = &[
    FacetGroup::Change,
    FacetGroup::Status,
    FacetGroup::Update,
    FacetGroup::Relation,
    FacetGroup::Ecosystem,
    FacetGroup::Manifest,
];

pub const FACET_GROUPS: &[FacetGroup] = DELTA_FACET_GROUPS.split_at(1).1;

impl FacetGroup {
    pub fn title(self) -> ::texts::Text {
        match self {
            Self::Change => copy::DEPENDENCY_COLUMN_CHANGE,
            Self::Status => copy::DEPENDENCY_FACET_STATUS,
            Self::Update => copy::DEPENDENCY_FACET_UPDATE_TYPE,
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
    Cooling,
    Deferred,
    Skipped,
    UpToDate,
    NoKnownProblem,
    Unassessed,
    Unmaintained,
    Licence,
}

const STATUS_FACETS: [StatusFacet; 10] = [
    StatusFacet::Vulnerable,
    StatusFacet::Licence,
    StatusFacet::Unmaintained,
    StatusFacet::Outdated,
    StatusFacet::Cooling,
    StatusFacet::Deferred,
    StatusFacet::Skipped,
    StatusFacet::UpToDate,
    StatusFacet::NoKnownProblem,
    StatusFacet::Unassessed,
];

impl StatusFacet {
    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Vulnerable => copy::DEPENDENCY_FILTER_VULNERABLE,
            Self::Outdated => copy::DEPENDENCY_FILTER_OUTDATED,
            Self::Cooling => copy::DEPENDENCY_STATUS_COOLING,
            Self::Deferred => copy::DEPENDENCY_STATUS_DEFERRED,
            Self::Skipped => copy::DEPENDENCY_STATUS_SKIPPED,
            Self::UpToDate => copy::DEPENDENCY_FACET_UP_TO_DATE,
            Self::NoKnownProblem => copy::DEPENDENCY_STATUS_CLEAR,
            Self::Unassessed => copy::DEPENDENCY_FACET_UNASSESSED,
            Self::Unmaintained => copy::DEPENDENCY_GROUP_UNMAINTAINED,
            Self::Licence => copy::DEPENDENCY_GROUP_LICENCE,
        }
    }

    pub(super) fn of(status: &UpdateStatus) -> Self {
        match status {
            UpdateStatus::UpToDate => Self::UpToDate,
            UpdateStatus::Vulnerable { .. } => Self::Vulnerable,
            UpdateStatus::Cooling { .. } => Self::Cooling,
            UpdateStatus::Deferred { .. } => Self::Deferred,
            UpdateStatus::Waived { .. }
            | UpdateStatus::Accepted { .. }
            | UpdateStatus::Skipped { .. }
            | UpdateStatus::Stayed { .. } => Self::Skipped,
            UpdateStatus::Outdated { .. } => Self::Outdated,
        }
    }
}

const UPDATE_FACETS: [UpdateKind; 3] = [UpdateKind::Patch, UpdateKind::Minor, UpdateKind::Major];

fn update_label(kind: UpdateKind) -> ::texts::Text {
    match kind {
        UpdateKind::Patch => copy::DEPENDENCY_FACET_UPDATE_PATCH,
        UpdateKind::Minor => copy::DEPENDENCY_FACET_UPDATE_MINOR,
        UpdateKind::Major => copy::DEPENDENCY_FACET_UPDATE_MAJOR,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationFacet {
    Direct,
    Transitive,
}

const RELATION_FACETS: [RelationFacet; 2] = [RelationFacet::Direct, RelationFacet::Transitive];

impl RelationFacet {
    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Direct => copy::DEPENDENCY_FILTER_DIRECT,
            Self::Transitive => copy::DEPENDENCY_FILTER_TRANSITIVE,
        }
    }

    pub fn of(relation: &DependencyRelation) -> Self {
        match relation {
            DependencyRelation::Direct => Self::Direct,
            DependencyRelation::Transitive { .. } => Self::Transitive,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacetValue {
    Change(DeltaKind),
    Status(StatusFacet),
    Update(UpdateKind),
    Ecosystem(Ecosystem),
    Manifest(usize),
    Relation(RelationFacet),
}

fn slugify(label: &str) -> String {
    label
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(SLUG_SEPARATOR)
}

impl FacetValue {
    pub fn group(self) -> FacetGroup {
        match self {
            Self::Change(_) => FacetGroup::Change,
            Self::Status(_) => FacetGroup::Status,
            Self::Update(_) => FacetGroup::Update,
            Self::Ecosystem(_) => FacetGroup::Ecosystem,
            Self::Manifest(_) => FacetGroup::Manifest,
            Self::Relation(_) => FacetGroup::Relation,
        }
    }

    pub fn slug(self) -> String {
        match self {
            Self::Change(kind) => slugify(kind.label().as_str()),
            Self::Status(status) => slugify(status.label().as_str()),
            Self::Update(kind) => slugify(update_label(kind).as_str()),
            Self::Ecosystem(ecosystem) => slugify(copy::ecosystem_label(ecosystem)),
            Self::Manifest(index) => format!("manifest-{index}"),
            Self::Relation(relation) => slugify(relation.label().as_str()),
        }
    }

    pub(super) fn needs_versions(self, compare: bool) -> bool {
        match self {
            Self::Status(status) => !matches!(
                status,
                StatusFacet::Vulnerable
                    | StatusFacet::Unmaintained
                    | StatusFacet::Licence
                    | StatusFacet::NoKnownProblem
                    | StatusFacet::Unassessed
            ),
            Self::Update(_) => !compare,
            Self::Change(_) | Self::Ecosystem(_) | Self::Manifest(_) | Self::Relation(_) => false,
        }
    }

    fn matches(self, subject: &FacetSubject, manifests: &[String]) -> bool {
        match self {
            Self::Change(kind) => subject.change == Some(kind),
            Self::Status(status) => subject.status == status,
            Self::Update(kind) => subject.update == Some(kind),
            Self::Ecosystem(ecosystem) => subject.ecosystem == ecosystem,
            Self::Manifest(index) => {
                manifests.get(index).is_some_and(|manifest| subject.used_in.contains(manifest))
            }
            Self::Relation(relation) => subject.relation == Some(relation),
        }
    }
}

pub const CHIP_FACETS: [(FacetValue, ::texts::Text); 5] = [
    (FacetValue::Status(StatusFacet::Vulnerable), copy::DEPENDENCY_FILTER_VULNERABLE),
    (FacetValue::Status(StatusFacet::Licence), copy::DEPENDENCY_GROUP_LICENCE),
    (FacetValue::Status(StatusFacet::Unmaintained), copy::DEPENDENCY_GROUP_UNMAINTAINED),
    (FacetValue::Status(StatusFacet::Outdated), copy::DEPENDENCY_GROUP_UPDATE),
    (FacetValue::Status(StatusFacet::Unassessed), copy::DEPENDENCY_FACET_UNASSESSED),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetRowView {
    pub value: FacetValue,
    pub label: String,
    pub count: Option<usize>,
    pub selected: bool,
}

impl FacetRowView {
    pub fn count_text(&self) -> String {
        self.count
            .map_or_else(|| symbols::DEPENDENCY_CELL_EMPTY.to_owned(), |count| count.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetGroupView {
    pub group: FacetGroup,
    pub rows: Vec<FacetRowView>,
}

fn labelled<T: Copy>(
    items: impl IntoIterator<Item = T>,
    wrap: fn(T) -> FacetValue,
    label: fn(T) -> &'static str,
) -> Vec<(FacetValue, String)> {
    items.into_iter().map(|item| (wrap(item), label(item).to_owned())).collect()
}

pub(super) struct FacetSubject<'a> {
    pub(super) package: usize,
    pub(super) ecosystem: Ecosystem,
    pub(super) used_in: &'a [String],
    pub(super) status: StatusFacet,
    pub(super) update: Option<UpdateKind>,
    pub(super) relation: Option<RelationFacet>,
    pub(super) change: Option<DeltaKind>,
    pub(super) in_query: bool,
}

pub(super) struct FacetSelection<'a> {
    pub(super) selected: &'a [FacetValue],
    pub(super) manifests: &'a [String],
    pub(super) groups: &'a [FacetGroup],
}

impl FacetSelection<'_> {
    pub(super) fn passes(&self, subject: &FacetSubject, except: Option<FacetGroup>) -> bool {
        subject.in_query
            && self.groups.iter().filter(|group| Some(**group) != except).all(|group| {
                let mut chosen = self.selected.iter().filter(|value| value.group() == *group);
                chosen.clone().next().is_none()
                    || chosen.any(|value| value.matches(subject, self.manifests))
            })
    }

    fn values(&self, group: FacetGroup, ecosystems: &[Ecosystem]) -> Vec<(FacetValue, String)> {
        match group {
            FacetGroup::Change => {
                labelled(DeltaKind::ALL, FacetValue::Change, |item| DeltaKind::label(item).as_str())
            }
            FacetGroup::Status => labelled(STATUS_FACETS, FacetValue::Status, |item| {
                StatusFacet::label(item).as_str()
            }),
            FacetGroup::Update => {
                labelled(UPDATE_FACETS, FacetValue::Update, |item| update_label(item).as_str())
            }
            FacetGroup::Ecosystem => {
                labelled(ecosystems.iter().copied(), FacetValue::Ecosystem, copy::ecosystem_label)
            }
            FacetGroup::Manifest => self
                .manifests
                .iter()
                .enumerate()
                .map(|(index, manifest)| (FacetValue::Manifest(index), manifest.clone()))
                .collect(),
            FacetGroup::Relation => labelled(RELATION_FACETS, FacetValue::Relation, |item| {
                RelationFacet::label(item).as_str()
            }),
        }
    }

    pub(super) fn views(&self, subjects: &[FacetSubject]) -> Vec<FacetGroupView> {
        let mut ecosystems: Vec<Ecosystem> = Vec::new();
        for subject in subjects {
            if !ecosystems.contains(&subject.ecosystem) {
                ecosystems.push(subject.ecosystem);
            }
        }
        self.groups
            .iter()
            .map(|&group| FacetGroupView {
                group,
                rows: self
                    .values(group, &ecosystems)
                    .into_iter()
                    .map(|(value, label)| FacetRowView {
                        value,
                        label,
                        count: Some(
                            subjects
                                .iter()
                                .filter(|subject| {
                                    value.matches(subject, self.manifests)
                                        && self.passes(subject, Some(group))
                                })
                                .map(|subject| subject.package)
                                .collect::<HashSet<_>>()
                                .len(),
                        ),
                        selected: self.selected.contains(&value),
                    })
                    .collect(),
            })
            .collect()
    }
}

pub struct FacetFilter<'a> {
    pub selected: &'a [FacetValue],
    pub query: &'a str,
    pub manifests: &'a [String],
}

impl FacetFilter<'_> {
    fn selection(&self) -> FacetSelection<'_> {
        FacetSelection { selected: self.selected, manifests: self.manifests, groups: FACET_GROUPS }
    }

    pub fn passes(&self, node: &DependencyNode, facts: &NodeFacts, used_in: &[String]) -> bool {
        self.selection().passes(&facts.subject(0, node, used_in, self.query), None)
    }

    pub(super) fn groups(
        &self,
        nodes: &[DependencyNode],
        facts: &[NodeFacts],
        packages: &Packages,
    ) -> Vec<FacetGroupView> {
        let subjects: Vec<FacetSubject> = nodes
            .iter()
            .zip(facts)
            .enumerate()
            .map(|(key, (node, facts))| {
                facts.subject(packages.of(key), node, packages.used_in(key), self.query)
            })
            .collect();
        self.selection().views(&subjects)
    }
}

pub fn policy_applies(policy: &DependencyPolicy, node: &DependencyNode) -> bool {
    node.identity.ecosystem == policy.ecosystem
        && node.identity.ecosystem.same_package(&node.identity.name, &policy.package)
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
