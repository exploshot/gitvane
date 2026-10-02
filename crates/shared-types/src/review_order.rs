use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, ReviewOrderRuleSource, ReviewOrderRulesRejection};
use specta::Type;

use crate::review_analysis::ReviewNodeId;

pub const REVIEW_ORDER_RULE_TABLE_VERSION: u32 = 1;
pub const MAX_REVIEW_RELATION_WEIGHT: i64 = 1_000;
pub const MAX_REVIEW_SIGNAL_WEIGHT_MAGNITUDE: i64 = 100;
pub const MAX_REVIEW_DERIVATION_RULES: usize = 256;
pub const MAX_REVIEW_ORDER_RULE_OVERRIDES: usize = 256;
pub const MAX_REVIEW_GLOB_BYTES: usize = 256;
pub const MAX_REVIEW_GLOB_WILDCARDS: usize = 8;
pub const MAX_REVIEW_REPOSITORY_ID_BYTES: usize = 4_096;
pub const REVIEW_RELATION_KIND_COUNT: usize = 6;
pub const REVIEW_SIGNAL_COUNT: usize = 9;
pub const REVIEW_ROLE_COUNT: usize = 6;
pub const UNRELATED_STACK_ID: &str = "unrelated-changes";
pub const UNRELATED_STACK_TITLE: &str = "Unrelated changes";
pub const DEFAULT_PRIMARY_SCORE_FLOOR: i64 = 12;
pub const DEFAULT_SECONDARY_SCORE_FLOOR: i64 = 4;
pub const DEFAULT_MIN_STACK_FILES: u32 = 2;
pub const DEFAULT_MAX_STACK_FILES: u32 = 40;
pub const DEFAULT_MAX_SYMBOL_FANOUT: u32 = 32;
pub const MAX_REVIEW_SYMBOL_BYTES: usize = 512;

const MIN_SCORE_FLOOR: i64 = -1_000;
const MAX_SCORE_FLOOR: i64 = 1_000;
const MIN_SYMBOL_FANOUT: u32 = 1;
const MAX_SYMBOL_FANOUT_LIMIT: u32 = 4_096;
const MIN_STACK_FILES_LIMIT: u32 = 1;
const MAX_STACK_FILES_LIMIT: u32 = 2_000;
const GLOB_WILDCARD_BYTES: [u8; 3] = *b"*?[";
const DIGEST_FIELD_SEPARATOR: u8 = 0x1f;
const DIGEST_RECORD_SEPARATOR: u8 = 0x1e;
const DIGEST_DOMAIN: &str = "ngg.review-order-rule-table.v1";

fn signal_weight_is_in_range(weight: i64) -> bool {
    (-MAX_REVIEW_SIGNAL_WEIGHT_MAGNITUDE..=MAX_REVIEW_SIGNAL_WEIGHT_MAGNITUDE).contains(&weight)
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    Type,
)]
#[serde(rename_all = "camelCase")]
pub enum ReviewRelationKind {
    SymbolDefUse,
    ModuleImport,
    TestSubject,
    GeneratedFrom,
    ConfigConsumer,
    SiblingPath,
}

pub const REVIEW_RELATION_KINDS: [ReviewRelationKind; REVIEW_RELATION_KIND_COUNT] = [
    ReviewRelationKind::SymbolDefUse,
    ReviewRelationKind::ModuleImport,
    ReviewRelationKind::TestSubject,
    ReviewRelationKind::GeneratedFrom,
    ReviewRelationKind::ConfigConsumer,
    ReviewRelationKind::SiblingPath,
];

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    Type,
)]
#[serde(rename_all = "camelCase")]
pub enum ReviewRole {
    Contract,
    Core,
    Caller,
    Test,
    Derived,
    Isolated,
}

pub const REVIEW_ROLES: [ReviewRole; REVIEW_ROLE_COUNT] = [
    ReviewRole::Contract,
    ReviewRole::Core,
    ReviewRole::Caller,
    ReviewRole::Test,
    ReviewRole::Derived,
    ReviewRole::Isolated,
];

impl ReviewRole {
    pub fn rank(self) -> u32 {
        match self {
            Self::Contract => 0,
            Self::Core => 1,
            Self::Caller => 2,
            Self::Test => 3,
            Self::Derived => 4,
            Self::Isolated => 5,
        }
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    Type,
)]
#[serde(rename_all = "camelCase")]
pub enum ReviewSignal {
    DefinesChangedSymbol,
    PublicSurface,
    FanOut,
    ChangeKindRank,
    ChangedLineBucket,
    IsolatedNode,
    TestOnly,
    FormattingOnly,
    GeneratedOrLockfile,
}

pub const REVIEW_SIGNALS: [ReviewSignal; REVIEW_SIGNAL_COUNT] = [
    ReviewSignal::DefinesChangedSymbol,
    ReviewSignal::PublicSurface,
    ReviewSignal::FanOut,
    ReviewSignal::ChangeKindRank,
    ReviewSignal::ChangedLineBucket,
    ReviewSignal::IsolatedNode,
    ReviewSignal::TestOnly,
    ReviewSignal::FormattingOnly,
    ReviewSignal::GeneratedOrLockfile,
];

impl ReviewSignal {
    pub fn default_weight(self) -> i64 {
        match self {
            Self::DefinesChangedSymbol => 8,
            Self::PublicSurface => 7,
            Self::FanOut => 3,
            Self::ChangeKindRank => 1,
            Self::ChangedLineBucket => 1,
            Self::IsolatedNode => -2,
            Self::TestOnly => -5,
            Self::FormattingOnly => -12,
            Self::GeneratedOrLockfile => -12,
        }
    }

    pub fn maximum_raw_value(self) -> i64 {
        match self {
            Self::FanOut => 16,
            Self::ChangeKindRank => 6,
            Self::ChangedLineBucket => 10,
            Self::DefinesChangedSymbol
            | Self::PublicSurface
            | Self::IsolatedNode
            | Self::TestOnly
            | Self::FormattingOnly
            | Self::GeneratedOrLockfile => 1,
        }
    }

    pub fn is_penalty(self) -> bool {
        matches!(
            self,
            Self::IsolatedNode | Self::TestOnly | Self::FormattingOnly | Self::GeneratedOrLockfile
        )
    }

    pub fn accepts_weight(self, weight: i64) -> bool {
        if !signal_weight_is_in_range(weight) {
            return false;
        }
        if self.is_penalty() { weight <= 0 } else { weight >= 0 }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::DefinesChangedSymbol => "definesChangedSymbol",
            Self::PublicSurface => "publicSurface",
            Self::FanOut => "fanOut",
            Self::ChangeKindRank => "changeKindRank",
            Self::ChangedLineBucket => "changedLineBucket",
            Self::IsolatedNode => "isolatedNode",
            Self::TestOnly => "testOnly",
            Self::FormattingOnly => "formattingOnly",
            Self::GeneratedOrLockfile => "generatedOrLockfile",
        }
    }
}

impl ReviewRelationKind {
    pub fn default_weight(self) -> i64 {
        match self {
            Self::SymbolDefUse => 10,
            Self::ModuleImport => 8,
            Self::TestSubject => 6,
            Self::GeneratedFrom => 5,
            Self::ConfigConsumer => 4,
            Self::SiblingPath => 1,
        }
    }

    pub fn admits(self, evidence: &ReviewRelationEvidence) -> bool {
        matches!(
            (self, evidence),
            (Self::SymbolDefUse, ReviewRelationEvidence::SharedSymbol { .. })
                | (Self::ModuleImport, ReviewRelationEvidence::ImportSpecifier { .. })
                | (
                    Self::TestSubject,
                    ReviewRelationEvidence::SharedSymbol { .. }
                        | ReviewRelationEvidence::PathAffinity { .. }
                )
                | (Self::GeneratedFrom, ReviewRelationEvidence::DerivationRule { .. })
                | (Self::ConfigConsumer, ReviewRelationEvidence::DerivationRule { .. })
                | (Self::SiblingPath, ReviewRelationEvidence::PathAffinity { .. })
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::SymbolDefUse => "symbolDefUse",
            Self::ModuleImport => "moduleImport",
            Self::TestSubject => "testSubject",
            Self::GeneratedFrom => "generatedFrom",
            Self::ConfigConsumer => "configConsumer",
            Self::SiblingPath => "siblingPath",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ReviewRelationEvidence {
    SharedSymbol {
        symbol: String,
    },
    ImportSpecifier {
        specifier: String,
    },
    PathAffinity {
        #[serde(rename = "sharedPrefix")]
        shared_prefix: String,
    },
    DerivationRule {
        #[serde(rename = "sourceGlob")]
        source_glob: String,
        #[serde(rename = "derivedGlob")]
        derived_glob: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRelation {
    pub from_node_id: ReviewNodeId,
    pub to_node_id: ReviewNodeId,
    pub kind: ReviewRelationKind,
    pub weight: i64,
    pub evidence: ReviewRelationEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ReviewSignalValue {
    Available {
        #[serde(rename = "rawValue")]
        raw_value: i64,
    },
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewScoreComponent {
    pub signal: ReviewSignal,
    pub value: ReviewSignalValue,
    pub weight: i64,
    pub contribution: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ReviewOrderReason {
    NoRelationEvidence,
    RoleRank {
        role: ReviewRole,
    },
    DefinesSharedSymbol {
        symbol: String,
        #[serde(rename = "dependentCount")]
        dependent_count: u32,
    },
    FollowsDependency {
        #[serde(rename = "relationKind")]
        relation_kind: ReviewRelationKind,
        #[serde(rename = "nodeId")]
        node_id: ReviewNodeId,
    },
    CycleBroken {
        #[serde(rename = "relationKind")]
        relation_kind: ReviewRelationKind,
        #[serde(rename = "nodeId")]
        node_id: ReviewNodeId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewNodeRanking {
    pub role: ReviewRole,
    pub order_rank: u32,
    pub order_reason: ReviewOrderReason,
    pub score: i64,
    pub score_breakdown: Vec<ReviewScoreComponent>,
}

impl ReviewNodeRanking {
    pub fn unmeasured(order_rank: u32, table: &ReviewOrderRuleTable) -> Self {
        Self {
            role: ReviewRole::Isolated,
            order_rank,
            order_reason: ReviewOrderReason::NoRelationEvidence,
            score: 0,
            score_breakdown: table
                .signal_weights
                .iter()
                .map(|entry| ReviewScoreComponent {
                    signal: entry.signal,
                    value: ReviewSignalValue::Unavailable,
                    weight: entry.weight,
                    contribution: 0,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ReviewStackCohesion {
    RelationComponent {
        #[serde(rename = "relationCount")]
        relation_count: u32,
    },
    PathAffinity {
        #[serde(rename = "sharedPrefix")]
        shared_prefix: String,
    },
    Unrelated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRelationWeight {
    pub kind: ReviewRelationKind,
    pub weight: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewSignalWeight {
    pub signal: ReviewSignal,
    pub weight: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewDerivationRule {
    pub kind: ReviewRelationKind,
    pub source_glob: String,
    pub derived_glob: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewOrderRuleTable {
    pub relation_weights: Vec<ReviewRelationWeight>,
    pub signal_weights: Vec<ReviewSignalWeight>,
    pub derivations: Vec<ReviewDerivationRule>,
    pub primary_score_floor: i64,
    pub secondary_score_floor: i64,
    pub minimum_stack_files: u32,
    pub maximum_stack_files: u32,
    pub maximum_symbol_fanout: u32,
}

impl Default for ReviewOrderRuleTable {
    fn default() -> Self {
        Self {
            relation_weights: REVIEW_RELATION_KINDS
                .into_iter()
                .map(|kind| ReviewRelationWeight { kind, weight: kind.default_weight() })
                .collect(),
            signal_weights: REVIEW_SIGNALS
                .into_iter()
                .map(|signal| ReviewSignalWeight { signal, weight: signal.default_weight() })
                .collect(),
            derivations: Vec::new(),
            primary_score_floor: DEFAULT_PRIMARY_SCORE_FLOOR,
            secondary_score_floor: DEFAULT_SECONDARY_SCORE_FLOOR,
            minimum_stack_files: DEFAULT_MIN_STACK_FILES,
            maximum_stack_files: DEFAULT_MAX_STACK_FILES,
            maximum_symbol_fanout: DEFAULT_MAX_SYMBOL_FANOUT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewOrderRuleOverride {
    pub repository_remote_id: String,
    pub table: ReviewOrderRuleTable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewOrderRules {
    pub version: u32,
    pub global: ReviewOrderRuleTable,
    pub overrides: Vec<ReviewOrderRuleOverride>,
}

impl Default for ReviewOrderRules {
    fn default() -> Self {
        Self {
            version: REVIEW_ORDER_RULE_TABLE_VERSION,
            global: ReviewOrderRuleTable::default(),
            overrides: Vec::new(),
        }
    }
}

fn rejected(table_source: &ReviewOrderRuleSource, reason: ReviewOrderRulesRejection) -> Error {
    Error::ReviewOrderRules { table_source: table_source.clone(), reason }
}

fn validate_glob(table_source: &ReviewOrderRuleSource, glob: &str) -> Result<()> {
    let wildcards = glob.bytes().filter(|byte| GLOB_WILDCARD_BYTES.contains(byte)).count();
    let rejected_shape = glob.is_empty()
        || glob.len() > MAX_REVIEW_GLOB_BYTES
        || glob.chars().any(char::is_control)
        || glob.starts_with('/')
        || glob.contains('\\')
        || wildcards > MAX_REVIEW_GLOB_WILDCARDS
        || glob.split('/').any(|component| component == "." || component == "..");
    if rejected_shape {
        return Err(rejected(
            table_source,
            ReviewOrderRulesRejection::DerivationGlobRejected { glob: glob.to_owned() },
        ));
    }
    Ok(())
}

impl ReviewOrderRuleTable {
    pub fn validated(&self, table_source: &ReviewOrderRuleSource) -> Result<&Self> {
        if self.relation_weights.len() != REVIEW_RELATION_KIND_COUNT
            || self.relation_weights.iter().map(|entry| entry.kind).ne(REVIEW_RELATION_KINDS)
        {
            return Err(rejected(
                table_source,
                ReviewOrderRulesRejection::RelationWeightsNotCanonical,
            ));
        }
        for entry in &self.relation_weights {
            if entry.weight < 1 || entry.weight > MAX_REVIEW_RELATION_WEIGHT {
                return Err(rejected(
                    table_source,
                    ReviewOrderRulesRejection::RelationWeightOutOfRange {
                        relation_kind: entry.kind.name().to_owned(),
                        weight: entry.weight,
                    },
                ));
            }
        }
        if self.signal_weights.len() != REVIEW_SIGNAL_COUNT
            || self.signal_weights.iter().map(|entry| entry.signal).ne(REVIEW_SIGNALS)
        {
            return Err(rejected(
                table_source,
                ReviewOrderRulesRejection::SignalWeightsNotCanonical,
            ));
        }
        for entry in &self.signal_weights {
            if !signal_weight_is_in_range(entry.weight) {
                return Err(rejected(
                    table_source,
                    ReviewOrderRulesRejection::SignalWeightOutOfRange {
                        signal: entry.signal.name().to_owned(),
                        weight: entry.weight,
                    },
                ));
            }
            if !entry.signal.accepts_weight(entry.weight) {
                return Err(rejected(
                    table_source,
                    ReviewOrderRulesRejection::SignalWeightSignReversed {
                        signal: entry.signal.name().to_owned(),
                        weight: entry.weight,
                    },
                ));
            }
        }
        if self.primary_score_floor <= self.secondary_score_floor
            || !(MIN_SCORE_FLOOR..=MAX_SCORE_FLOOR).contains(&self.primary_score_floor)
            || !(MIN_SCORE_FLOOR..=MAX_SCORE_FLOOR).contains(&self.secondary_score_floor)
        {
            return Err(rejected(
                table_source,
                ReviewOrderRulesRejection::ScoreFloorsNotOrdered {
                    primary: self.primary_score_floor,
                    secondary: self.secondary_score_floor,
                },
            ));
        }
        if self.minimum_stack_files < MIN_STACK_FILES_LIMIT
            || self.minimum_stack_files > self.maximum_stack_files
            || self.maximum_stack_files > MAX_STACK_FILES_LIMIT
        {
            return Err(rejected(
                table_source,
                ReviewOrderRulesRejection::StackSizeBoundsInvalid {
                    minimum: self.minimum_stack_files,
                    maximum: self.maximum_stack_files,
                },
            ));
        }
        if !(MIN_SYMBOL_FANOUT..=MAX_SYMBOL_FANOUT_LIMIT).contains(&self.maximum_symbol_fanout) {
            return Err(rejected(
                table_source,
                ReviewOrderRulesRejection::SymbolFanoutOutOfRange {
                    maximum: self.maximum_symbol_fanout,
                },
            ));
        }
        if self.derivations.len() > MAX_REVIEW_DERIVATION_RULES {
            return Err(rejected(
                table_source,
                ReviewOrderRulesRejection::DerivationRuleCountExceeded {
                    count: self.derivations.len(),
                    limit: MAX_REVIEW_DERIVATION_RULES,
                },
            ));
        }
        for rule in &self.derivations {
            validate_glob(table_source, &rule.source_glob)?;
            validate_glob(table_source, &rule.derived_glob)?;
        }
        Ok(self)
    }

    pub fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        hash_text(&mut hasher, DIGEST_DOMAIN);
        hasher.update([DIGEST_RECORD_SEPARATOR]);
        for entry in &self.relation_weights {
            hash_text(&mut hasher, entry.kind.name());
            hasher.update([DIGEST_FIELD_SEPARATOR]);
            hash_text(&mut hasher, &entry.weight.to_string());
            hasher.update([DIGEST_RECORD_SEPARATOR]);
        }
        for entry in &self.signal_weights {
            hash_text(&mut hasher, entry.signal.name());
            hasher.update([DIGEST_FIELD_SEPARATOR]);
            hash_text(&mut hasher, &entry.weight.to_string());
            hasher.update([DIGEST_RECORD_SEPARATOR]);
        }
        for rule in &self.derivations {
            hash_text(&mut hasher, rule.kind.name());
            hasher.update([DIGEST_FIELD_SEPARATOR]);
            hash_text(&mut hasher, &rule.source_glob);
            hasher.update([DIGEST_FIELD_SEPARATOR]);
            hash_text(&mut hasher, &rule.derived_glob);
            hasher.update([DIGEST_RECORD_SEPARATOR]);
        }
        for scalar in [
            self.primary_score_floor,
            self.secondary_score_floor,
            i64::from(self.minimum_stack_files),
            i64::from(self.maximum_stack_files),
            i64::from(self.maximum_symbol_fanout),
        ] {
            hash_text(&mut hasher, &scalar.to_string());
            hasher.update([DIGEST_RECORD_SEPARATOR]);
        }
        hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

fn hash_text(hasher: &mut Sha256, value: &str) {
    hasher.update(value.len().to_string().as_bytes());
    hasher.update([DIGEST_FIELD_SEPARATOR]);
    hasher.update(value.as_bytes());
}

impl ReviewOrderRules {
    pub fn validated(&self) -> Result<&Self> {
        let table_source = &ReviewOrderRuleSource::Global;
        if self.version != REVIEW_ORDER_RULE_TABLE_VERSION {
            return Err(rejected(
                table_source,
                ReviewOrderRulesRejection::UnsupportedVersion { version: self.version },
            ));
        }
        self.global.validated(table_source)?;
        if self.overrides.len() > MAX_REVIEW_ORDER_RULE_OVERRIDES {
            return Err(rejected(
                table_source,
                ReviewOrderRulesRejection::OverrideCountExceeded {
                    count: self.overrides.len(),
                    limit: MAX_REVIEW_ORDER_RULE_OVERRIDES,
                },
            ));
        }
        let mut repositories = std::collections::BTreeSet::new();
        for entry in &self.overrides {
            let repository_remote_id = entry.repository_remote_id.as_str();
            if repository_remote_id.is_empty()
                || repository_remote_id.len() > MAX_REVIEW_REPOSITORY_ID_BYTES
                || repository_remote_id.chars().any(char::is_control)
            {
                return Err(rejected(
                    table_source,
                    ReviewOrderRulesRejection::OverrideRepositoryInvalid {
                        repository_remote_id: repository_remote_id.to_owned(),
                    },
                ));
            }
            if !repositories.insert(repository_remote_id) {
                return Err(rejected(
                    table_source,
                    ReviewOrderRulesRejection::OverrideRepositoryRepeated {
                        repository_remote_id: repository_remote_id.to_owned(),
                    },
                ));
            }
            entry.table.validated(&ReviewOrderRuleSource::RepositoryOverride {
                repository_remote_id: repository_remote_id.to_owned(),
            })?;
        }
        Ok(self)
    }

    pub fn resolve(
        &self,
        repository_remote_id: &str,
    ) -> (&ReviewOrderRuleTable, ReviewOrderRuleSource) {
        match self.overrides.iter().find(|entry| entry.repository_remote_id == repository_remote_id)
        {
            Some(entry) => (
                &entry.table,
                ReviewOrderRuleSource::RepositoryOverride {
                    repository_remote_id: repository_remote_id.to_owned(),
                },
            ),
            None => (&self.global, ReviewOrderRuleSource::Global),
        }
    }
}
