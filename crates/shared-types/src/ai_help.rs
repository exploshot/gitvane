use std::fmt;

use serde::{Deserialize, Serialize};

use crate::account_registry::AccountId;

pub const AI_HELP_MAX_QUESTION_BYTES: usize = 4_096;
pub const AI_HELP_MAX_ANSWER_BYTES: usize = 16_384;
pub const AI_HELP_MAX_MATERIAL_BYTES: usize = 192 * 1_024;
pub const AI_HELP_MAX_PER_FILE_BYTES: usize = 32 * 1_024;
pub const AI_HELP_REQUEST_TIMEOUT_SECONDS: u64 = 125;
pub const AI_HELP_TEST_QUESTION: &str =
    "Reply with one short sentence confirming you can read this.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AiHelpFunction {
    Message,
    Explain,
    Split,
}

impl AiHelpFunction {
    pub const ALL: [Self; 3] = [Self::Message, Self::Explain, Self::Split];

    pub fn consent_scope(self) -> AiHelpConsentScope {
        match self {
            Self::Message => AiHelpConsentScope::StagedChanges,
            Self::Explain | Self::Split => AiHelpConsentScope::History,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AiHelpConsentScope {
    StagedChanges,
    History,
    CodeSearch,
}

impl AiHelpConsentScope {
    pub const ALL: [Self; 2] = [Self::StagedChanges, Self::History];

    pub fn granted_with(self) -> &'static [Self] {
        match self {
            Self::StagedChanges => &[Self::StagedChanges],
            Self::History => &Self::ALL,
            Self::CodeSearch => &[Self::CodeSearch],
        }
    }

    pub fn declined_with(self) -> &'static [Self] {
        match self {
            Self::StagedChanges | Self::History => &Self::ALL,
            Self::CodeSearch => &[Self::CodeSearch],
        }
    }

    pub fn asked(self) -> &'static str {
        match self {
            Self::StagedChanges => {
                "This yes covers commit messages only: the staged changes, the commit being amended, the commit rules and earlier commit titles. Explain and Split ask again."
            }
            Self::History => {
                "This yes covers commit messages, Explain and Split: staged and unstaged changes, the commit rules and earlier commit titles, and the messages and changes of any commit, range or file in the history."
            }
            Self::CodeSearch => {
                "This yes covers code search by meaning: the text of this repository's files and your search words. Commit messages, Explain and Split ask separately."
            }
        }
    }
}

impl fmt::Display for AiHelpConsentScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::StagedChanges => "commit messages from staged changes",
            Self::History => "Explain and Split, with unstaged changes and the history",
            Self::CodeSearch => "code search by meaning, with the text of the files",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AiHelpService {
    #[default]
    Off,
    Local {
        address: String,
    },
    Account {
        account: AccountId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum AiHelpModelAssignment {
    Shared { model: String },
    PerFunction { message: String, explain: String, split: String },
}

impl Default for AiHelpModelAssignment {
    fn default() -> Self {
        Self::Shared { model: String::new() }
    }
}

impl AiHelpModelAssignment {
    pub fn model_for(&self, function: AiHelpFunction) -> &str {
        match self {
            Self::Shared { model } => model,
            Self::PerFunction { message, explain, split } => match function {
                AiHelpFunction::Message => message,
                AiHelpFunction::Explain => explain,
                AiHelpFunction::Split => split,
            },
        }
    }

    pub fn distinct_models(&self) -> Vec<&str> {
        self.models_within(&AiHelpConsentScope::ALL)
    }

    pub fn models_within(&self, scopes: &[AiHelpConsentScope]) -> Vec<&str> {
        AiHelpFunction::ALL
            .into_iter()
            .filter(|function| scopes.contains(&function.consent_scope()))
            .fold(Vec::new(), |mut models, function| {
                let model = self.model_for(function);
                if !models.contains(&model) {
                    models.push(model);
                }
                models
            })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiHelpSettings {
    pub service: AiHelpService,
    pub models: AiHelpModelAssignment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeMeaningChoice {
    pub service: AiHelpService,
    pub model: String,
    pub dimensions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiHelpAccountIdentity {
    pub id: AccountId,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiHelpServiceIdentity {
    pub address: String,
    pub account: Option<AiHelpAccountIdentity>,
    pub models: AiHelpModelAssignment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AiHelpProblem {
    AccountUnavailable,
    AddressNotAllowed,
    KeychainUnavailable,
    KeyMissing,
    OpenAiKeysDisabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredAiHelpConsent {
    pub directory_identity: String,
    pub service_identity: String,
    pub granted: bool,
    pub set_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AiHelpConsentState {
    NotRequired,
    Granted,
    NeedsConsent,
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialOmission {
    SecretLooking,
    Ignored,
    Binary,
    Budget,
    TooLarge,
    OutsideRepository,
    NotRegularFile,
    Missing,
    Unreadable { detail: String },
}

impl fmt::Display for MaterialOmission {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::SecretLooking => "looks like a secret",
            Self::Ignored => "ignored by this repository",
            Self::Binary => "binary",
            Self::Budget => "did not fit",
            Self::TooLarge => "too large",
            Self::OutsideRepository => "outside this repository",
            Self::NotRegularFile => "not a regular file",
            Self::Missing => "file not found",
            Self::Unreadable { detail } => return write!(formatter, "cannot be read: {detail}"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialShortenReason {
    Generated,
    LockFile,
    LongContext,
}

impl fmt::Display for MaterialShortenReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Generated => "a generated file",
            Self::LockFile => "a lock file",
            Self::LongContext => "shortened to fit",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OmittedMaterial {
    pub path: String,
    pub reason: MaterialOmission,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortenedMaterial {
    pub path: String,
    pub reason: MaterialShortenReason,
    pub kept_bytes: usize,
    pub original_bytes: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiHelpAnswerFacts {
    pub cut_off: bool,
    pub omitted: Vec<OmittedMaterial>,
    pub shortened: Vec<ShortenedMaterial>,
    pub named_only: Vec<String>,
}
