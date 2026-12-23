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
    pub tracked: Vec<String>,
    pub untracked: Vec<String>,
    pub ignored: Vec<String>,
    pub carry_available: bool,
    pub agree_stash_untracked: bool,
    pub busy: bool,
}

impl SwitchDialogState {
    pub fn blocked_by_ignored(&self) -> bool {
        !self.ignored.is_empty()
    }

    pub fn needs_untracked_consent(&self) -> bool {
        !self.untracked.is_empty()
    }

    pub fn choice_enabled(&self, choice: SwitchChangesChoice) -> bool {
        if self.blocked_by_ignored() {
            return false;
        }
        if self.needs_untracked_consent() && !self.agree_stash_untracked {
            return false;
        }
        match choice {
            SwitchChangesChoice::Unspecified => false,
            SwitchChangesChoice::Carry => self.carry_available,
            SwitchChangesChoice::StashAndSwitch | SwitchChangesChoice::StashAndReturn => true,
        }
    }
}
