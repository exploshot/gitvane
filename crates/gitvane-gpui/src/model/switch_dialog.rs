use shared_types::SwitchChangesChoice;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchDialogAction {
    ToggleUntrackedConsent,
    Choose(SwitchChangesChoice),
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchDialogState {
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
                self.head_oid.is_some() && self.head_branch.is_some()
            }
        }
    }
}
