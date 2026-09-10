#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StackRejection {
    #[error("stack definition holds {count} entries, more than the {max} an operation may scan")]
    TooManyEntries { count: usize, max: usize },
    #[error("branch name '{branch_name}' appears more than once in the stack")]
    DuplicateBranchName { branch_name: String },
    #[error("branch '{branch_name}' declares base '{base_branch}', which is not in the stack")]
    DanglingBase { branch_name: String, base_branch: String },
    #[error("stack base relationships form a cycle: {cycle:?}")]
    CycleDetected { cycle: Vec<String> },
    #[error("branch '{branch_name}' tip is not a descendant of base commit '{base_oid}'")]
    BaseNotAncestorOfTip { branch_name: String, base_oid: String },
    #[error("no observed tip was supplied for branch '{branch_name}'")]
    ObservedTipMissing { branch_name: String },
}
