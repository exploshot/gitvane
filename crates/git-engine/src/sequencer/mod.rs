pub(crate) mod messages;
pub(crate) mod pick;
pub(crate) mod rebase;
pub(crate) mod todo;

use git2::Oid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepAction {
    Pick,
    Revert { mainline: u32 },
}

pub(crate) struct StepOptions<'a> {
    pub(crate) action: StepAction,
    pub(crate) commit: bool,
    pub(crate) drop_empty: bool,
    pub(crate) allow_fast_forward: bool,
    pub(crate) reflog: &'a str,
}

pub(crate) enum StepResult {
    Committed(Oid),
    Skipped,
    Conflict { oid: Oid, paths: Vec<Vec<u8>> },
    Empty { oid: Oid },
}

pub(crate) use pick::run_step;
