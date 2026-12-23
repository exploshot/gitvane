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

impl KeyText {
    pub fn secret(&self) -> shared_errors::Result<ModelSecret> {
        ModelSecret::new(self.0.trim().as_bytes().to_vec())
    }
}

impl std::fmt::Debug for KeyText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(copy::MODEL_FIELD_KEY)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelField {
    Label,
    Url,
    Model,
    Key,
    Code,
    LimitUsd,
    LimitTokens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModelLane {
    #[default]
    Claude,
    OpenRouter,
    Compatible,
    OpenAi,
}

impl ModelLane {
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => copy::MODEL_LANE_CLAUDE,
            Self::OpenRouter => copy::MODEL_LANE_OPENROUTER,
            Self::Compatible => copy::MODEL_LANE_COMPATIBLE,
            Self::OpenAi => copy::MODEL_LANE_OPENAI,
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Claude => copy::MODEL_CLAUDE_KEY_HELP,
            Self::OpenRouter => copy::MODEL_OPENROUTER_HELP,
            Self::Compatible => copy::MODEL_ENDPOINT_HELP,
            Self::OpenAi => copy::MODEL_OPENAI_KEY_HELP,
        }
    }

    const CORE: [Self; 3] = [Self::Claude, Self::OpenRouter, Self::Compatible];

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
    pub fn summary(self) -> &'static str {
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

impl ModelField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Label => copy::MODEL_FIELD_LABEL,
            Self::Url => copy::MODEL_FIELD_ENDPOINT,
            Self::Model => copy::MODEL_FIELD_MODEL,
            Self::Key => copy::MODEL_FIELD_KEY,
            Self::Code => copy::MODEL_ANTIGRAVITY_CODE,
            Self::LimitUsd => copy::MODEL_FIELD_LIMIT_USD,
            Self::LimitTokens => copy::MODEL_FIELD_LIMIT_TOKENS,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Label => copy::MODEL_FIELD_LABEL_PLACEHOLDER,
            Self::Url => copy::MODEL_FIELD_ENDPOINT_PLACEHOLDER,
            Self::Model => copy::MODEL_FIELD_MODEL_PLACEHOLDER,
            Self::Key => copy::MODEL_FIELD_KEY_PLACEHOLDER,
            Self::Code => copy::MODEL_ANTIGRAVITY_CODE,
            Self::LimitUsd | Self::LimitTokens => copy::MODEL_FIELD_LIMIT_PLACEHOLDER,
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
    Code {
        account: String,
    },
}

fn limit_help(limit: RunSpendingLimit) -> &'static str {
    match limit {
        RunSpendingLimit::UsdCents(_) => copy::MODEL_LIMIT_USD_HELP,
        RunSpendingLimit::Tokens(_) => copy::MODEL_LIMIT_TOKENS_HELP,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelForm {
    mode: Mode,
    lane: ModelLane,
    lane_menu: bool,
    openai_keys: bool,
    label: String,
    url: String,
    model: String,
    limit: String,
    key: KeyText,
    code: String,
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
            code: String::new(),
            cap: theme::MODEL_MIN_CONCURRENCY,
        }
    }
}

impl ModelForm {
    pub fn entering_code(&self) -> bool {
        matches!(self.mode, Mode::Code { .. })
    }

    pub fn removing(&self) -> Option<&str> {
        match &self.mode {
            Mode::Remove { label, .. } => Some(label),
            _ => None,
        }
    }

    pub fn adding(&self) -> bool {
        self.mode == Mode::Add
    }

    pub fn dialog(&self) -> Option<(&'static str, &'static str)> {
        match self.mode {
            Mode::Closed | Mode::Remove { .. } => None,
            Mode::Add => Some((copy::MODEL_ADD_TITLE, copy::MODEL_ADD_SUBMIT)),
            Mode::ReplaceKey { .. } => {
                Some((copy::MODEL_ACTION_REPLACE_KEY, copy::MODEL_ACTION_REPLACE_KEY))
            }
            Mode::Rename { .. } => Some((copy::MODEL_RENAME_TITLE, copy::MODEL_RENAME_SUBMIT)),
            Mode::Code { .. } => {
                Some((copy::MODEL_ANTIGRAVITY_ENTER_CODE, copy::MODEL_ANTIGRAVITY_SEND_CODE))
            }
            Mode::Limit { .. } => Some((copy::MODEL_ACTION_LIMIT, copy::MODEL_LIMIT_SUBMIT)),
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

    pub fn open_code(&mut self, account: String) {
        *self = Self { mode: Mode::Code { account }, ..Self::default() };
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

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn lane(&self) -> ModelLane {
        self.lane
    }

    pub fn lane_menu(&self) -> bool {
        self.lane_menu
    }

    pub fn set_lane_menu(&mut self, open: bool) {
        self.lane_menu = open;
    }

    pub fn openai_keys(&self) -> bool {
        self.openai_keys
    }

    pub fn help(&self) -> Option<&'static str> {
        match self.mode {
            Mode::Add => Some(self.lane.help()),
            Mode::ReplaceKey { .. } => Some(copy::MODEL_REPLACE_HELP),
            Mode::Limit { limit, .. } => Some(limit_help(limit)),
            _ => None,
        }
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
            (Mode::Add, ModelLane::Claude | ModelLane::OpenAi) => {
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
            (Mode::Code { .. }, _) => &[ModelField::Code],
            (Mode::Limit { limit: RunSpendingLimit::UsdCents(_), .. }, _) => {
                &[ModelField::LimitUsd]
            }
            (Mode::Limit { limit: RunSpendingLimit::Tokens(_), .. }, _) => {
                &[ModelField::LimitTokens]
            }
            (Mode::Closed | Mode::Remove { .. }, _) => &[],
        }
    }

    pub fn text(&self, field: ModelField) -> &str {
        match field {
            ModelField::Label => &self.label,
            ModelField::Url => &self.url,
            ModelField::Model => &self.model,
            ModelField::Key => &self.key.0,
            ModelField::Code => &self.code,
            ModelField::LimitUsd | ModelField::LimitTokens => &self.limit,
        }
    }

    pub fn set_text(&mut self, field: ModelField, text: String) {
        match field {
            ModelField::Label => self.label = text,
            ModelField::Url => self.url = text,
            ModelField::Model => self.model = text,
            ModelField::Key => self.key = KeyText(Zeroizing::new(text)),
            ModelField::Code => self.code = text,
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
            Mode::Code { account } => Ok(ManagedCommand::SubmitModelCode {
                account: account.clone(),
                code: self.code.trim().to_owned(),
            }),
            Mode::Remove { account, revision, .. } => Ok(ManagedCommand::RemoveModel {
                account: account.clone(),
                revision: revision.clone(),
            }),
            Mode::Rename { account, revision } => Ok(ManagedCommand::RenameModel {
                account: account.clone(),
                label,
                revision: revision.clone(),
            }),
            Mode::Limit { account, limit, revision } => Ok(ManagedCommand::SetModelLimit {
                account: account.clone(),
                limit: limit
                    .parse_amount(&self.limit)
                    .map_err(|_| ModelFormRefusal::InvalidLimit(limit_help(*limit)))?,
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
