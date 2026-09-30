use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewRepositoryPhase {
    Resolving,
    PreparingRepository,
    Analyzing,
    Complete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewAnalysisStage {
    ProcessingFiles,
    Grouping,
    BuildingStacks,
    Saving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRepositoryProgress {
    pub phase: ReviewRepositoryPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<ReviewAnalysisStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_done: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_total: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stacks_done: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stacks_total: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stacks_persisted: Option<u32>,
}
