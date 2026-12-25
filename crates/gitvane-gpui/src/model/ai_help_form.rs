use shared_types::account_registry::AccountId;
use shared_types::ai_help::{AiHelpModelAssignment, AiHelpService, AiHelpSettings};

use super::enum_metadata;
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
    PickDiscoveredModel(String),
    Find,
    Test,
    Save,
    BeginRevoke(String),
    OpenModelProviders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiHelpFormRefusal {
    AddressRequired,
    AccountRequired,
    ModelRequired(AiHelpFormField),
}

impl AiHelpFormRefusal {
    pub fn summary(self) -> &'static str {
        match self {
            Self::AddressRequired => copy::AI_HELP_FORM_ADDRESS_REQUIRED,
            Self::AccountRequired => copy::AI_HELP_FORM_ACCOUNT_REQUIRED,
            Self::ModelRequired(_) => copy::AI_HELP_FORM_MODEL_REQUIRED,
        }
    }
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
        }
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
        self.choice = choice;
        self.service_menu = false;
    }

    pub fn set_account(&mut self, account: AccountId) {
        self.account = Some(account);
        self.account_menu = false;
    }

    pub fn set_per_function(&mut self, per_function: bool) {
        self.per_function = per_function;
        self.assignment_menu = false;
    }

    pub fn apply_local_discovery(&mut self, address: String) {
        self.choice = AiHelpServiceChoice::Local;
        self.address = address;
    }

    pub fn apply_discovered_model(&mut self, model: String) {
        self.shared_model = model.clone();
        self.message_model = model.clone();
        self.explain_model = model.clone();
        self.split_model = model;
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
        match field {
            AiHelpFormField::Address => self.address = value,
            AiHelpFormField::SharedModel => self.shared_model = value,
            AiHelpFormField::MessageModel => self.message_model = value,
            AiHelpFormField::ExplainModel => self.explain_model = value,
            AiHelpFormField::SplitModel => self.split_model = value,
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
