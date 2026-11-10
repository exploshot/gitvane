use shared_types::account_registry::{AccountCredentialReference, AccountToolKind};

use crate::copy;
use crate::model::ManagedCommand;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFormAction {
    Toggle,
    Focus(ModelField),
    CycleLane,
    CycleTool,
    FewerRuns,
    MoreRuns,
    Submit,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelField {
    Label,
    Credential,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelLane {
    ApiKey,
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFormRefusal {
    Incomplete(ModelField, ModelLane),
    InvalidEndpoint,
}

impl ModelFormRefusal {
    pub fn summary(self) -> &'static str {
        match self {
            Self::Incomplete(..) => copy::MODEL_FORM_INCOMPLETE,
            Self::InvalidEndpoint => copy::MODEL_FORM_ENDPOINT_INVALID,
        }
    }

    pub fn detail(self) -> String {
        match self {
            Self::Incomplete(field, lane) => copy::account_field_required(field.label(lane)),
            Self::InvalidEndpoint => copy::MODEL_ENDPOINT_HELP.to_owned(),
        }
    }
}

impl ModelField {
    pub fn label(self, lane: ModelLane) -> &'static str {
        match (self, lane) {
            (Self::Label, _) => copy::MODEL_FIELD_LABEL,
            (Self::Credential, ModelLane::ApiKey) => copy::MODEL_FIELD_KEYCHAIN,
            (Self::Credential, ModelLane::Local) => copy::MODEL_FIELD_ENDPOINT,
        }
    }

    pub fn placeholder(self, lane: ModelLane) -> &'static str {
        match (self, lane) {
            (Self::Label, _) => copy::MODEL_FIELD_LABEL_PLACEHOLDER,
            (Self::Credential, ModelLane::ApiKey) => copy::MODEL_FIELD_KEYCHAIN_PLACEHOLDER,
            (Self::Credential, ModelLane::Local) => copy::MODEL_FIELD_ENDPOINT_PLACEHOLDER,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Closed,
    Add,
    Rename {
        account: String,
        revision: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelForm {
    mode: Mode,
    lane: ModelLane,
    tool: AccountToolKind,
    focus: Option<ModelField>,
    label: String,
    credential: String,
    cap: usize,
}

impl Default for ModelForm {
    fn default() -> Self {
        Self {
            mode: Mode::Closed,
            lane: ModelLane::ApiKey,
            tool: AccountToolKind::Codex,
            focus: None,
            label: String::new(),
            credential: String::new(),
            cap: copy::MODEL_MIN_CONCURRENCY,
        }
    }
}

impl ModelForm {
    pub fn is_open(&self) -> bool {
        self.mode != Mode::Closed
    }

    pub fn renaming(&self) -> bool {
        matches!(self.mode, Mode::Rename { .. })
    }

    pub fn toggle(&mut self) {
        *self = match self.mode {
            Mode::Add => Self::default(),
            _ => Self { mode: Mode::Add, ..Self::default() },
        };
    }

    pub fn open_rename(&mut self, account: String, label: String, revision: String) {
        *self = Self {
            mode: Mode::Rename { account, revision },
            label,
            focus: Some(ModelField::Label),
            ..Self::default()
        };
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn lane(&self) -> ModelLane {
        self.lane
    }

    pub fn lane_label(&self) -> &'static str {
        match self.lane {
            ModelLane::ApiKey => copy::MODEL_LANE_API_KEY,
            ModelLane::Local => copy::MODEL_LANE_LOCAL,
        }
    }

    pub fn tool_label(&self) -> &'static str {
        copy::tool_name(self.tool)
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn cycle_lane(&mut self) {
        self.lane = match self.lane {
            ModelLane::ApiKey => ModelLane::Local,
            ModelLane::Local => ModelLane::ApiKey,
        };
        self.credential.clear();
    }

    pub fn cycle_tool(&mut self) {
        self.tool = match self.tool {
            AccountToolKind::Codex => AccountToolKind::ClaudeCode,
            AccountToolKind::ClaudeCode => AccountToolKind::Codex,
        };
    }

    pub fn fewer_runs(&mut self) {
        self.cap = self.cap.saturating_sub(1).max(copy::MODEL_MIN_CONCURRENCY);
    }

    pub fn more_runs(&mut self) {
        self.cap = self.cap.saturating_add(1);
    }

    pub fn fields(&self) -> &'static [ModelField] {
        match self.mode {
            Mode::Add => &[ModelField::Label, ModelField::Credential],
            Mode::Rename { .. } => &[ModelField::Label],
            Mode::Closed => &[],
        }
    }

    pub fn focused(&self) -> Option<ModelField> {
        self.focus
    }

    pub fn focus(&mut self, field: Option<ModelField>) {
        self.focus = field;
    }

    pub fn focus_next(&mut self) {
        let fields = self.fields();
        self.focus = self.focus.and_then(|current| {
            let position = fields.iter().position(|field| *field == current)?;
            fields.get((position + 1) % fields.len()).copied()
        });
    }

    pub fn text(&self, field: ModelField) -> &str {
        match field {
            ModelField::Label => &self.label,
            ModelField::Credential => &self.credential,
        }
    }

    pub fn set_text(&mut self, field: ModelField, text: String) {
        match field {
            ModelField::Label => self.label = text,
            ModelField::Credential => self.credential = text,
        }
    }

    pub fn submit(&self) -> Result<ManagedCommand, ModelFormRefusal> {
        let label = self.label.trim();
        if label.is_empty() {
            return Err(ModelFormRefusal::Incomplete(ModelField::Label, self.lane));
        }
        let credential = self.credential.trim();
        match &self.mode {
            Mode::Closed => Err(ModelFormRefusal::Incomplete(ModelField::Label, self.lane)),
            Mode::Rename { account, revision } => Ok(ManagedCommand::RenameModel {
                account: account.clone(),
                label: label.to_owned(),
                revision: revision.clone(),
            }),
            Mode::Add if credential.is_empty() => {
                Err(ModelFormRefusal::Incomplete(ModelField::Credential, self.lane))
            }
            Mode::Add => Ok(ManagedCommand::AddModel {
                tool: self.tool,
                label: label.to_owned(),
                credential: self.reference(credential)?,
                cap: self.cap,
            }),
        }
    }

    fn reference(&self, credential: &str) -> Result<AccountCredentialReference, ModelFormRefusal> {
        match self.lane {
            ModelLane::ApiKey => {
                Ok(AccountCredentialReference::ApiKey { handle: credential.to_owned() })
            }
            ModelLane::Local
                if credential.len() > copy::MODEL_ENDPOINT_PREFIX.len()
                    && credential.starts_with(copy::MODEL_ENDPOINT_PREFIX) =>
            {
                Ok(AccountCredentialReference::Endpoint { url: credential.to_owned() })
            }
            ModelLane::Local => Err(ModelFormRefusal::InvalidEndpoint),
        }
    }
}
