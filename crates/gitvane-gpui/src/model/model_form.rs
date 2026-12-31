use crate::symbols;
use gitvane_core::model_providers::ModelKeyService;
use providers::model_keys::ModelSecret;
use shared_types::account_registry::{
    OPENROUTER_DEFAULT_MODEL, OPENROUTER_SERVICE_URL, RunSpendingLimit, validate_service_url,
};
use team_docs::Zeroizing;

use crate::copy;
use crate::model::ManagedCommand;
use crate::theme;

const URL_SEPARATOR: char = '/';

#[derive(Clone, Default, PartialEq, Eq)]
pub struct KeyText(Zeroizing<String>);

impl From<String> for KeyText {
    fn from(text: String) -> Self {
        Self(Zeroizing::new(text))
    }
}

impl KeyText {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn secret(&self) -> shared_errors::Result<ModelSecret> {
        ModelSecret::new(self.0.trim().as_bytes().to_vec())
    }
}

impl std::fmt::Debug for KeyText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(copy::MODEL_FIELD_KEY.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelFormAction {
    OpenAdd,
    Edit(ModelField, String),
    SetLaneMenu(bool),
    PickLane(ModelLane),
    FewerRuns,
    MoreRuns,
    Submit,
    Cancel,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ModelField {
        Label => (copy::MODEL_FIELD_LABEL.as_str(), copy::MODEL_FIELD_LABEL_PLACEHOLDER.as_str()),
        Url => (copy::MODEL_FIELD_ENDPOINT.as_str(), symbols::MODEL_FIELD_ENDPOINT_PLACEHOLDER),
        Model => (copy::MODEL_FIELD_MODEL.as_str(), copy::MODEL_FIELD_MODEL_PLACEHOLDER.as_str()),
        Key => (copy::MODEL_FIELD_KEY.as_str(), copy::MODEL_FIELD_KEY_PLACEHOLDER.as_str()),
        LimitUsd => (copy::MODEL_FIELD_LIMIT_USD.as_str(), copy::MODEL_FIELD_LIMIT_PLACEHOLDER.as_str()),
        LimitTokens => (copy::MODEL_FIELD_LIMIT_TOKENS.as_str(), copy::MODEL_FIELD_LIMIT_PLACEHOLDER.as_str()),
    }
    label: &'static str = 0;
    placeholder: &'static str = 1;
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ModelLane {
        #[default]
        Claude => (copy::MODEL_LANE_CLAUDE.as_str(), &copy::ABOUT_MODEL_LANE_CLAUDE),
        Gemini => (copy::MODEL_LANE_GEMINI.as_str(), &copy::ABOUT_MODEL_LANE_GEMINI),
        OpenRouter => (copy::MODEL_LANE_OPENROUTER.as_str(), &copy::ABOUT_MODEL_LANE_OPENROUTER),
        Compatible => (copy::MODEL_LANE_COMPATIBLE.as_str(), &copy::ABOUT_MODEL_LANE_COMPATIBLE),
        OpenAi => (copy::MODEL_LANE_OPENAI.as_str(), &copy::ABOUT_MODEL_LANE_OPENAI),
    }
    label: &'static str = 0;
    about: &'static copy::About = 1;
}

impl ModelLane {
    const CORE: [Self; 4] = [Self::Claude, Self::Gemini, Self::OpenRouter, Self::Compatible];

    pub fn choices(openai_keys: bool) -> Vec<Self> {
        let mut choices = Self::CORE.to_vec();
        if openai_keys {
            choices.push(Self::OpenAi);
        }
        choices
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFormRefusal {
    Incomplete(ModelField),
    InvalidEndpoint,
    InvalidLimit(&'static str),
}

impl ModelFormRefusal {
    pub fn summary(self) -> ::texts::Text {
        match self {
            Self::Incomplete(_) => copy::MODEL_FORM_INCOMPLETE,
            Self::InvalidEndpoint => copy::MODEL_FORM_ENDPOINT_INVALID,
            Self::InvalidLimit(_) => copy::MODEL_FORM_LIMIT_INVALID,
        }
    }

    pub fn detail(self) -> String {
        match self {
            Self::Incomplete(field) => copy::account_field_required(field.label()),
            Self::InvalidEndpoint => copy::MODEL_ENDPOINT_HELP.to_owned(),
            Self::InvalidLimit(help) => help.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Closed,
    Add,
    ReplaceKey {
        account: String,
    },
    Rename {
        account: String,
        revision: String,
    },
    Limit {
        account: String,
        limit: RunSpendingLimit,
        revision: String,
    },
    Remove {
        account: String,
        label: String,
        revision: String,
    },
    AntigravityTerms {
        account: Option<String>,
        sign_in: bool,
    },
}

fn limit_help(limit: RunSpendingLimit) -> ::texts::Text {
    match limit {
        RunSpendingLimit::UsdCents(_) => copy::MODEL_LIMIT_USD_HELP,
        RunSpendingLimit::Tokens(_) => copy::MODEL_LIMIT_TOKENS_HELP,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelForm {
    mode: Mode,
    lane: ModelLane,
    pub lane_menu: bool,
    openai_keys: bool,
    label: String,
    url: String,
    model: String,
    limit: String,
    key: KeyText,
    cap: usize,
}

impl Default for ModelForm {
    fn default() -> Self {
        Self {
            mode: Mode::Closed,
            lane: ModelLane::default(),
            lane_menu: false,
            openai_keys: false,
            label: String::new(),
            url: String::new(),
            model: String::new(),
            limit: String::new(),
            key: KeyText::default(),
            cap: theme::MODEL_MIN_CONCURRENCY,
        }
    }
}

impl ModelForm {
    pub fn removing(&self) -> Option<&str> {
        match &self.mode {
            Mode::Remove { label, .. } => Some(label),
            _ => None,
        }
    }

    pub fn antigravity_terms_sign_in(&self) -> Option<bool> {
        match self.mode {
            Mode::AntigravityTerms { sign_in, .. } => Some(sign_in),
            _ => None,
        }
    }

    pub fn adding(&self) -> bool {
        self.mode == Mode::Add
    }

    pub fn dialog(&self) -> Option<(&'static str, &'static str)> {
        match self.mode {
            Mode::Closed | Mode::Remove { .. } | Mode::AntigravityTerms { .. } => None,
            Mode::Add => Some((copy::MODEL_ADD_TITLE.as_str(), copy::MODEL_ADD_SUBMIT.as_str())),
            Mode::ReplaceKey { .. } => Some((
                copy::MODEL_ACTION_REPLACE_KEY.as_str(),
                copy::MODEL_ACTION_REPLACE_KEY.as_str(),
            )),
            Mode::Rename { .. } => {
                Some((copy::MODEL_RENAME_TITLE.as_str(), copy::MODEL_RENAME_SUBMIT.as_str()))
            }
            Mode::Limit { .. } => {
                Some((copy::MODEL_ACTION_LIMIT.as_str(), copy::MODEL_LIMIT_SUBMIT.as_str()))
            }
        }
    }

    pub fn open_add(&mut self, openai_keys: bool) {
        *self = Self { mode: Mode::Add, openai_keys, ..Self::default() };
    }

    pub fn open_replace_key(&mut self, account: String) {
        *self = Self { mode: Mode::ReplaceKey { account }, ..Self::default() };
    }

    pub fn open_rename(&mut self, account: String, label: String, revision: String) {
        *self = Self { mode: Mode::Rename { account, revision }, label, ..Self::default() };
    }

    pub fn open_limit(&mut self, account: String, limit: RunSpendingLimit, revision: String) {
        *self = Self {
            mode: Mode::Limit { account, limit, revision },
            limit: limit.amount_text(),
            ..Self::default()
        };
    }

    pub fn open_remove(&mut self, account: String, label: String, revision: String) {
        *self = Self { mode: Mode::Remove { account, label, revision }, ..Self::default() };
    }

    pub fn open_antigravity_terms(&mut self, account: Option<String>, sign_in: bool) {
        *self = Self { mode: Mode::AntigravityTerms { account, sign_in }, ..Self::default() };
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn lane(&self) -> ModelLane {
        self.lane
    }

    pub fn openai_keys(&self) -> bool {
        self.openai_keys
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn pick_lane(&mut self, lane: ModelLane) {
        self.lane_menu = false;
        if lane == self.lane {
            return;
        }
        self.lane = lane;
        self.key = KeyText::default();
        self.model = match self.lane {
            ModelLane::OpenRouter => OPENROUTER_DEFAULT_MODEL.to_owned(),
            _ => String::new(),
        };
    }

    pub fn fewer_runs(&mut self) {
        self.cap = self.cap.saturating_sub(1).max(theme::MODEL_MIN_CONCURRENCY);
    }

    pub fn more_runs(&mut self) {
        self.cap = self.cap.saturating_add(1);
    }

    pub fn fields(&self) -> &'static [ModelField] {
        match (&self.mode, self.lane) {
            (Mode::Add, ModelLane::Claude | ModelLane::Gemini | ModelLane::OpenAi) => {
                &[ModelField::Label, ModelField::Key]
            }
            (Mode::Add, ModelLane::OpenRouter) => {
                &[ModelField::Label, ModelField::Model, ModelField::Key]
            }
            (Mode::Add, ModelLane::Compatible) => {
                &[ModelField::Label, ModelField::Url, ModelField::Model, ModelField::Key]
            }
            (Mode::ReplaceKey { .. }, _) => &[ModelField::Key],
            (Mode::Rename { .. }, _) => &[ModelField::Label],
            (Mode::Limit { limit: RunSpendingLimit::UsdCents(_), .. }, _) => {
                &[ModelField::LimitUsd]
            }
            (Mode::Limit { limit: RunSpendingLimit::Tokens(_), .. }, _) => {
                &[ModelField::LimitTokens]
            }
            (Mode::Closed | Mode::Remove { .. } | Mode::AntigravityTerms { .. }, _) => &[],
        }
    }

    pub fn text(&self, field: ModelField) -> &str {
        match field {
            ModelField::Label => &self.label,
            ModelField::Url => &self.url,
            ModelField::Model => &self.model,
            ModelField::Key => &self.key.0,
            ModelField::LimitUsd | ModelField::LimitTokens => &self.limit,
        }
    }

    pub fn set_text(&mut self, field: ModelField, text: String) {
        match field {
            ModelField::Label => self.label = text,
            ModelField::Url => self.url = text,
            ModelField::Model => self.model = text,
            ModelField::Key => self.key = KeyText(Zeroizing::new(text)),
            ModelField::LimitUsd | ModelField::LimitTokens => self.limit = text,
        }
    }

    pub fn submit(&self) -> Result<ManagedCommand, ModelFormRefusal> {
        if let Some(missing) =
            self.fields().iter().find(|field| self.text(**field).trim().is_empty())
        {
            return Err(ModelFormRefusal::Incomplete(*missing));
        }
        let label = self.label.trim().to_owned();
        match &self.mode {
            Mode::Closed => Err(ModelFormRefusal::Incomplete(ModelField::Label)),
            Mode::Remove { account, revision, .. } => Ok(ManagedCommand::RemoveModel {
                account: account.clone(),
                revision: revision.clone(),
            }),
            Mode::AntigravityTerms { account, sign_in: true } => {
                Ok(ManagedCommand::ConfirmAntigravityTerms { account: account.clone() })
            }
            Mode::AntigravityTerms { sign_in: false, .. } => {
                Ok(ManagedCommand::AcceptAntigravityTerms)
            }
            Mode::Rename { account, revision } => Ok(ManagedCommand::RenameModel {
                account: account.clone(),
                label,
                revision: revision.clone(),
            }),
            Mode::Limit { account, limit, revision } => Ok(ManagedCommand::SetModelLimit {
                account: account.clone(),
                limit: limit
                    .parse_amount(&self.limit)
                    .map_err(|_| ModelFormRefusal::InvalidLimit(limit_help(*limit).as_str()))?,
                revision: revision.clone(),
            }),
            Mode::ReplaceKey { account } => Ok(ManagedCommand::ReplaceModelKey {
                account: account.clone(),
                key: self.key.clone(),
            }),
            Mode::Add => Ok(ManagedCommand::AddModel {
                service: self.service()?,
                label,
                key: self.key.clone(),
                cap: self.cap,
            }),
        }
    }

    fn service(&self) -> Result<ModelKeyService, ModelFormRefusal> {
        let model = self.model.trim().to_owned();
        match self.lane {
            ModelLane::Claude => Ok(ModelKeyService::Anthropic),
            ModelLane::OpenAi => Ok(ModelKeyService::OpenAi),
            ModelLane::Gemini => Ok(ModelKeyService::Gemini),
            ModelLane::OpenRouter => {
                Ok(ModelKeyService::Compatible { url: OPENROUTER_SERVICE_URL.to_owned(), model })
            }
            ModelLane::Compatible => {
                let url = self.url.trim().trim_end_matches(URL_SEPARATOR).to_owned();
                validate_service_url(&url).map_err(|_| ModelFormRefusal::InvalidEndpoint)?;
                Ok(ModelKeyService::Compatible { url, model })
            }
        }
    }
}
