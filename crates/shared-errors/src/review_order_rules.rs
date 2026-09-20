#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReviewOrderRuleSource {
    #[error("the global review order rule table")]
    Global,
    #[error("the review order rule override for repository '{repository_remote_id}'")]
    RepositoryOverride { repository_remote_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReviewOrderRulesRejection {
    #[error("review order rule table version {version} is unsupported")]
    UnsupportedVersion { version: u32 },
    #[error("review order relation weights are not the canonical relation kind sequence")]
    RelationWeightsNotCanonical,
    #[error("review order signal weights are not the canonical signal sequence")]
    SignalWeightsNotCanonical,
    #[error("review order relation weight {weight} for '{relation_kind}' is outside its range")]
    RelationWeightOutOfRange { relation_kind: String, weight: i64 },
    #[error("review order signal weight {weight} for '{signal}' is outside its range")]
    SignalWeightOutOfRange { signal: String, weight: i64 },
    #[error("review order signal weight {weight} for '{signal}' reverses the signal's sign")]
    SignalWeightSignReversed { signal: String, weight: i64 },
    #[error("review order primary floor {primary} does not exceed secondary floor {secondary}")]
    ScoreFloorsNotOrdered { primary: i64, secondary: i64 },
    #[error("review order stack size bounds {minimum}..={maximum} are invalid")]
    StackSizeBoundsInvalid { minimum: u32, maximum: u32 },
    #[error("review order symbol fanout cap {maximum} is outside its range")]
    SymbolFanoutOutOfRange { maximum: u32 },
    #[error("review order derivation rule count {count} exceeds the limit of {limit}")]
    DerivationRuleCountExceeded { count: usize, limit: usize },
    #[error("review order derivation glob '{glob}' is not a bounded repository-relative pattern")]
    DerivationGlobRejected { glob: String },
    #[error("review order override count {count} exceeds the limit of {limit}")]
    OverrideCountExceeded { count: usize, limit: usize },
    #[error("review order override repeats repository '{repository_remote_id}'")]
    OverrideRepositoryRepeated { repository_remote_id: String },
    #[error("review order override repository '{repository_remote_id}' is invalid")]
    OverrideRepositoryInvalid { repository_remote_id: String },
}
