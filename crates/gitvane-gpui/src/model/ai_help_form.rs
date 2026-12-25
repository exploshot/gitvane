use gitvane_core::ai_help::{AiHelpConsentRecord, LocalAiHelpProblem, LocalAiHelpSearch};
use shared_types::account_registry::{AccountId, AccountProfile};
use shared_types::ai_help::{AiHelpModelAssignment, AiHelpService, AiHelpSettings};

use crate::copy;
use crate::model::ManagedCommand;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AiHelpServiceChoice {
    #[default]
    Off,
    Local,
    Account,
}

impl AiHelpServiceChoice {
    pub const ALL: [Self; 3] = [Self::Off, Self::Local, Self::Account];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => copy::AI_HELP_CHOICE_OFF,
            Self::Local => copy::AI_HELP_CHOICE_LOCAL,
            Self::Account => copy::AI_HELP_CHOICE_ACCOUNT,
        }
    }
}

enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum AiHelpFormField {
        Address => (copy::AI_HELP_FIELD_ADDRESS, copy::AI_HELP_ADDRESS_PLACEHOLDER),
        SharedModel => (copy::AI_HELP_FIELD_SHARED_MODEL, copy::AI_HELP_MODEL_PLACEHOLDER),
        MessageModel => (copy::AI_HELP_FIELD_MESSAGE_MODEL, copy::AI_HELP_MODEL_PLACEHOLDER),
        ExplainModel => (copy::AI_HELP_FIELD_EXPLAIN_MODEL, copy::AI_HELP_MODEL_PLACEHOLDER),
        SplitModel => (copy::AI_HELP_FIELD_SPLIT_MODEL, copy::AI_HELP_MODEL_PLACEHOLDER),
    }
    label: &'static str = 0;
    placeholder: &'static str = 1;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiHelpAction {
    SetChoice(AiHelpServiceChoice),
    SetServiceMenu(bool),
    SetAccount(AccountId),
    SetAccountMenu(bool),
    SetPerFunction(bool),
    SetAssignmentMenu(bool),
    Edit(AiHelpFormField, String),
    SetModelMenu(Option<AiHelpFormField>),
    PickDiscoveredModel(AiHelpFormField, String),
    CheckAddress,
    Find,
    Test,
    Save,
    BeginRevoke(AiHelpConsentRecord),
    OpenModelProviders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiHelpFormRefusal {
    AddressRequired,
    AccountRequired,
    AccountUnavailable,
    ModelRequired(AiHelpFormField),
}

impl AiHelpFormRefusal {
    pub fn summary(self) -> &'static str {
        match self {
            Self::AddressRequired => copy::AI_HELP_FORM_ADDRESS_REQUIRED,
            Self::AccountRequired => copy::AI_HELP_FORM_ACCOUNT_REQUIRED,
            Self::AccountUnavailable => copy::AI_HELP_ACCOUNT_UNAVAILABLE,
            Self::ModelRequired(_) => copy::AI_HELP_FORM_MODEL_REQUIRED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiHelpDiscovery {
    Ignored,
    NotFound { silent: Vec<String>, problems: Vec<LocalAiHelpProblem> },
    Found { models: Vec<String>, problems: Vec<LocalAiHelpProblem> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiHelpAccountState<'a> {
    Unchosen,
    Unavailable,
    Available(&'a AccountProfile),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AiHelpLoad {
    #[default]
    Loading,
    Failed,
    Loaded,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct AiHelpForm {
    pub choice: AiHelpServiceChoice,
    pub address: String,
    pub account: Option<AccountId>,
    pub per_function: bool,
    shared_model: String,
    message_model: String,
    explain_model: String,
    split_model: String,
    service_menu: bool,
    account_menu: bool,
    assignment_menu: bool,
    model_menu: Option<AiHelpFormField>,
    pub saved_changed: bool,
    pub test_line: Option<String>,
    pub test_failed: bool,
}

impl AiHelpForm {
    pub fn from_settings(settings: &AiHelpSettings) -> Self {
        let (choice, address, account) = match &settings.service {
            AiHelpService::Off => (AiHelpServiceChoice::Off, String::new(), None),
            AiHelpService::Local { address } => (AiHelpServiceChoice::Local, address.clone(), None),
            AiHelpService::Account { account } => {
                (AiHelpServiceChoice::Account, String::new(), Some(account.clone()))
            }
        };
        let (per_function, shared_model, message_model, explain_model, split_model) =
            match &settings.models {
                AiHelpModelAssignment::Shared { model } => {
                    (false, model.clone(), model.clone(), model.clone(), model.clone())
                }
                AiHelpModelAssignment::PerFunction { message, explain, split } => {
                    (true, message.clone(), message.clone(), explain.clone(), split.clone())
                }
            };
        Self {
            choice,
            address,
            account,
            per_function,
            shared_model,
            message_model,
            explain_model,
            split_model,
            service_menu: false,
            account_menu: false,
            assignment_menu: false,
            ..Self::default()
        }
    }

    pub fn account_state<'a>(&self, accounts: &'a [AccountProfile]) -> AiHelpAccountState<'a> {
        match &self.account {
            None => AiHelpAccountState::Unchosen,
            Some(id) => match accounts.iter().find(|profile| &profile.id == id) {
                Some(profile) => AiHelpAccountState::Available(profile),
                None => AiHelpAccountState::Unavailable,
            },
        }
    }

    pub fn submit_with_accounts(
        &self,
        accounts: &[AccountProfile],
    ) -> Result<ManagedCommand, AiHelpFormRefusal> {
        if self.choice == AiHelpServiceChoice::Account {
            match self.account_state(accounts) {
                AiHelpAccountState::Unchosen => return Err(AiHelpFormRefusal::AccountRequired),
                AiHelpAccountState::Unavailable => {
                    return Err(AiHelpFormRefusal::AccountUnavailable);
                }
                AiHelpAccountState::Available(_) => {}
            }
        }
        self.submit()
    }

    pub fn invalidate_test(&mut self) {
        self.test_line = None;
        self.test_failed = false;
    }

    pub fn accept_test(
        &mut self,
        settings: &AiHelpSettings,
        line: Option<String>,
        failed: bool,
    ) -> bool {
        if !self.matches_settings(settings) {
            return false;
        }
        self.test_line = line;
        self.test_failed = failed;
        true
    }

    pub fn reload(&mut self, previous: &AiHelpSettings, next: &AiHelpSettings) {
        if previous == next {
            return;
        }
        if self.matches_settings(previous) {
            *self = Self::from_settings(next);
        } else {
            self.saved_changed = !self.matches_settings(next);
        }
    }

    pub fn mark_saved(&mut self) {
        self.saved_changed = false;
    }

    pub fn model_menu(&self) -> Option<AiHelpFormField> {
        self.model_menu
    }

    pub fn set_model_menu(&mut self, field: Option<AiHelpFormField>) {
        self.model_menu = field;
    }

    pub fn service_menu(&self) -> bool {
        self.service_menu
    }

    pub fn set_service_menu(&mut self, open: bool) {
        self.service_menu = open;
    }

    pub fn account_menu(&self) -> bool {
        self.account_menu
    }

    pub fn set_account_menu(&mut self, open: bool) {
        self.account_menu = open;
    }

    pub fn assignment_menu(&self) -> bool {
        self.assignment_menu
    }

    pub fn set_assignment_menu(&mut self, open: bool) {
        self.assignment_menu = open;
    }

    pub fn matches_settings(&self, settings: &AiHelpSettings) -> bool {
        match self.submit() {
            Ok(ManagedCommand::SetAiHelpSettings(draft)) => &draft == settings,
            _ => false,
        }
    }

    pub fn set_choice(&mut self, choice: AiHelpServiceChoice) {
        let previous = self.submit();
        self.choice = choice;
        self.invalidate_changed_test(previous);
        self.service_menu = false;
    }

    pub fn set_account(&mut self, account: AccountId) {
        let previous = self.submit();
        self.account = Some(account);
        self.invalidate_changed_test(previous);
        self.account_menu = false;
    }

    pub fn set_per_function(&mut self, per_function: bool) {
        let previous = self.submit();
        self.per_function = per_function;
        self.invalidate_changed_test(previous);
        self.assignment_menu = false;
    }

    pub fn complete_discovery(
        &mut self,
        address: &str,
        cancelled: bool,
        outcome: shared_errors::Result<LocalAiHelpSearch>,
    ) -> shared_errors::Result<AiHelpDiscovery> {
        if cancelled || !self.matches_discovery(address) {
            return Ok(AiHelpDiscovery::Ignored);
        }
        match outcome {
            Err(shared_errors::Error::AiHelp {
                reason: shared_errors::AiHelpRefusal::Cancelled,
            }) => Ok(AiHelpDiscovery::Ignored),
            Err(error) => Err(error),
            Ok(LocalAiHelpSearch { service: None, silent, problems }) => {
                Ok(AiHelpDiscovery::NotFound { silent, problems })
            }
            Ok(LocalAiHelpSearch { service: Some(found), problems, .. }) => {
                if self.apply_local_discovery(address, found.address) {
                    Ok(AiHelpDiscovery::Found { models: found.models, problems })
                } else {
                    Ok(AiHelpDiscovery::Ignored)
                }
            }
        }
    }

    fn matches_discovery(&self, address: &str) -> bool {
        self.choice == AiHelpServiceChoice::Local && self.address.trim() == address
    }

    pub fn apply_local_discovery(&mut self, requested_address: &str, address: String) -> bool {
        if !self.matches_discovery(requested_address) {
            return false;
        }
        self.set_text(AiHelpFormField::Address, address);
        true
    }

    pub fn fields(&self) -> &'static [AiHelpFormField] {
        if self.per_function {
            &[
                AiHelpFormField::Address,
                AiHelpFormField::MessageModel,
                AiHelpFormField::ExplainModel,
                AiHelpFormField::SplitModel,
            ]
        } else {
            &[AiHelpFormField::Address, AiHelpFormField::SharedModel]
        }
    }

    pub fn text(&self, field: AiHelpFormField) -> &str {
        match field {
            AiHelpFormField::Address => &self.address,
            AiHelpFormField::SharedModel => &self.shared_model,
            AiHelpFormField::MessageModel => &self.message_model,
            AiHelpFormField::ExplainModel => &self.explain_model,
            AiHelpFormField::SplitModel => &self.split_model,
        }
    }

    pub fn set_text(&mut self, field: AiHelpFormField, value: String) {
        let previous = self.submit();
        match field {
            AiHelpFormField::Address => self.address = value,
            AiHelpFormField::SharedModel => self.shared_model = value,
            AiHelpFormField::MessageModel => self.message_model = value,
            AiHelpFormField::ExplainModel => self.explain_model = value,
            AiHelpFormField::SplitModel => self.split_model = value,
        }
        self.invalidate_changed_test(previous);
    }

    fn invalidate_changed_test(&mut self, previous: Result<ManagedCommand, AiHelpFormRefusal>) {
        if previous != self.submit() {
            self.invalidate_test();
        }
    }

    pub fn submit(&self) -> Result<ManagedCommand, AiHelpFormRefusal> {
        let service = match self.choice {
            AiHelpServiceChoice::Off => AiHelpService::Off,
            AiHelpServiceChoice::Local => {
                if self.address.trim().is_empty() {
                    return Err(AiHelpFormRefusal::AddressRequired);
                }
                AiHelpService::Local { address: self.address.trim().to_owned() }
            }
            AiHelpServiceChoice::Account => {
                let account = self.account.clone().ok_or(AiHelpFormRefusal::AccountRequired)?;
                AiHelpService::Account { account }
            }
        };
        if !matches!(self.choice, AiHelpServiceChoice::Off)
            && let Some(field) =
                self.fields().iter().skip(1).find(|field| self.text(**field).trim().is_empty())
        {
            return Err(AiHelpFormRefusal::ModelRequired(*field));
        }
        let models = if self.per_function {
            AiHelpModelAssignment::PerFunction {
                message: self.message_model.trim().to_owned(),
                explain: self.explain_model.trim().to_owned(),
                split: self.split_model.trim().to_owned(),
            }
        } else {
            AiHelpModelAssignment::Shared { model: self.shared_model.trim().to_owned() }
        };
        Ok(ManagedCommand::SetAiHelpSettings(AiHelpSettings { service, models }))
    }
}
