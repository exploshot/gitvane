use super::{CommandPlan, OperationPlan};
use crate::copy;
use shared_types::SwitchChangesChoice;

#[derive(Clone, Debug)]
pub enum SwitchDialogOperation {
    Checkout,
    Merge(Box<OperationPlan>),
    Pull(Box<CommandPlan>, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchDialogAction {
    ToggleUntrackedConsent,
    Choose(SwitchChangesChoice),
    Cancel,
}

#[derive(Clone, Debug)]
pub struct SwitchDialogState {
    pub operation: SwitchDialogOperation,
    pub target: String,
    pub reveal: Option<String>,
    pub head_oid: Option<String>,
    pub head_branch: Option<String>,
    pub tracked: Vec<String>,
    pub untracked: Vec<String>,
    pub ignored: Vec<String>,
    pub carry_available: bool,
    pub agree_stash_untracked: bool,
    pub busy: bool,
    pub head_moved: bool,
}

impl SwitchDialogState {
    pub fn title(&self) -> String {
        match &self.operation {
            SwitchDialogOperation::Checkout => copy::switch_dialog_title(&self.target),
            SwitchDialogOperation::Merge(_) => copy::MERGE_DIALOG_TITLE.to_owned(),
            SwitchDialogOperation::Pull(_, rebase) => {
                if *rebase { copy::PULL_REBASE_DIALOG_TITLE } else { copy::PULL_DIALOG_TITLE }
                    .to_owned()
            }
        }
    }

    pub fn stash_label(&self, returning: bool) -> ::texts::Text {
        match (&self.operation, returning) {
            (SwitchDialogOperation::Checkout, false) => copy::SWITCH_DIALOG_STASH_SWITCH,
            (SwitchDialogOperation::Checkout, true) => copy::SWITCH_DIALOG_STASH_RETURN,
            (SwitchDialogOperation::Merge(_), _) => copy::MERGE_DIALOG_STASH,
            (SwitchDialogOperation::Pull(..), _) => copy::PULL_DIALOG_STASH,
        }
    }

    pub fn choice_enabled(&self, choice: SwitchChangesChoice) -> bool {
        if !self.ignored.is_empty() {
            return false;
        }
        if !self.untracked.is_empty() && !self.agree_stash_untracked {
            return false;
        }
        match choice {
            SwitchChangesChoice::Unspecified => false,
            SwitchChangesChoice::Carry => self.carry_available,
            SwitchChangesChoice::StashAndSwitch => self.head_oid.is_some(),
            SwitchChangesChoice::StashAndReturn => {
                matches!(self.operation, SwitchDialogOperation::Checkout)
                    && self.head_oid.is_some()
                    && self.head_branch.is_some()
            }
        }
    }
}
