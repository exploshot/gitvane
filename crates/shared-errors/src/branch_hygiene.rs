use crate::stack::StackRejection;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BranchHygieneRejection {
    #[error("base ref must not be empty or contain control characters")]
    BaseRefMalformed,
    #[error("base ref '{base_ref}' does not resolve to a commit in this repository")]
    BaseRefUnresolved { base_ref: String },
    #[error("repository holds {count} local branches, more than the {max} a scan may classify")]
    TooManyLocalBranches { count: usize, max: usize },
    #[error("repository holds {count} worktrees, more than the {max} a scan may inspect")]
    TooManyWorktrees { count: usize, max: usize },
    #[error("scan bound {bound} is outside the supported range {min}..={max}")]
    ScanBoundOutOfRange { bound: usize, min: usize, max: usize },
    #[error("branch '{branch_name}' at {tip_oid} could not be compared: {reason}")]
    BranchDetectionRefused { branch_name: String, tip_oid: String, reason: Box<StackRejection> },
    #[error("branch '{branch_name}' has no commit at its tip")]
    BranchTipUnresolved { branch_name: String },
    #[error("ref '{ref_name}' is not valid UTF-8 and cannot be classified")]
    RefNameNotUtf8 { ref_name: String },
}
