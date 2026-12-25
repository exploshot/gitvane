use std::path::Path;
use std::sync::Mutex;

use serde::Deserialize;
use shared_errors::{AgentToolingRejection, Error, Result, TeamDocumentRejection};
use shared_types::AgentRunId;
use shared_types::repository_configuration::{ConfigurationRule, RepositoryConfiguration};
use store::SqlStore;
use team_docs::{MAX_AGENT_BYTES, rejected};

use crate::code_notes::{
    AuthoredCodeNote, CodeNoteDraft, CodeNotes, KeyVault, PERSON_EDIT, cut, line_range,
};
use crate::repository_scope::repository_identity_from_directory;

const SWITCH_RULE_ID: &str = "gitvane-code-notes.agent-write";
const SWITCH_RULE_VALUE: &str = "allowed";
const RUN_LABEL: &str = ", run ";
const UNNAMED_AGENT: &str = "unnamed agent";
const RUN_ID_HEX_BYTES: usize = 32;
const MAX_AGENT_NAME_BYTES: usize =
    MAX_AGENT_BYTES - RUN_LABEL.len() - RUN_ID_HEX_BYTES - PERSON_EDIT.len();
static ADDING: Mutex<()> = Mutex::new(());
pub const MAX_AGENT_RUN_NOTES: usize = 16;
pub const MAX_AGENT_RUN_NOTE_WRITES: usize = 48;
pub const MAX_AGENT_NOTE_BYTES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AgentNoteRequest {
    Add { path: String, line: Option<u32>, end_line: Option<u32>, text: String },
    Change { id: String, text: String },
    Remove { id: String },
}

pub fn agent_notes_allowed(store: &SqlStore, repository_identity: &str) -> Result<bool> {
    Ok(store::repository_configuration(store, repository_identity)?.is_some_and(|held| {
        held.rules().iter().any(|rule| {
            rule.enabled && rule.id == SWITCH_RULE_ID && rule.value == SWITCH_RULE_VALUE
        })
    }))
}

pub fn show_agent_notes_allowed(store: &SqlStore, common: &Path) -> Result<bool> {
    agent_notes_allowed(store, repository_identity_from_directory(common)?.as_str())
}

pub fn set_agent_notes_allowed(store: &SqlStore, common: &Path, allowed: bool) -> Result<()> {
    let identity = repository_identity_from_directory(common)?;
    store::update_repository_configuration(store, identity.as_str(), |current| {
        let mut rules = current.rules().to_vec();
        rules.retain(|rule| rule.id != SWITCH_RULE_ID);
        if allowed {
            rules.push(ConfigurationRule {
                id: SWITCH_RULE_ID.to_owned(),
                enabled: true,
                value: SWITCH_RULE_VALUE.to_owned(),
            });
        }
        RepositoryConfiguration::new_with_servers(
            current.scope().clone(),
            rules,
            current.skills().to_vec(),
            current.mcp_policy().clone(),
            current.mcp_servers().to_vec(),
        )
        .map_err(|reason| Error::RepositoryConfiguration { reason })
    })
}

pub fn agent_mark(provider: Option<&str>, run: AgentRunId) -> String {
    let name = match provider {
        Some(provider) => cut(provider, MAX_AGENT_NAME_BYTES),
        None => UNNAMED_AGENT,
    };
    format!("{name}{RUN_LABEL}{}", run.to_hex())
}

pub struct AgentNoteWriter<'a> {
    pub store: &'a SqlStore,
    pub repository_identity: &'a str,
    pub worktree: &'a str,
    pub agent: &'a str,
}

fn require_text(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(rejected(TeamDocumentRejection::EmptyThreadBody));
    }
    if text.len() > MAX_AGENT_NOTE_BYTES {
        return Err(rejected(TeamDocumentRejection::TooLarge));
    }
    Ok(())
}

impl AgentNoteWriter<'_> {
    pub fn write(
        &self,
        vault: &dyn KeyVault,
        request: AgentNoteRequest,
    ) -> Result<AuthoredCodeNote> {
        if !agent_notes_allowed(self.store, self.repository_identity)? {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
        }
        let notes = CodeNotes::new(self.store, self.worktree);
        match request {
            AgentNoteRequest::Add { path, line, end_line, text } => {
                require_text(&text)?;
                let lines = line_range(line, end_line);
                self.require_lines(&path, lines)?;
                notes.require_person_key(vault)?;
                let _adding =
                    ADDING.lock().map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
                if notes.count_of_agent(self.agent)? >= MAX_AGENT_RUN_NOTES {
                    return Err(rejected(TeamDocumentRejection::TooLarge));
                }
                let agent = Some(self.agent.to_owned());
                notes.add(vault, CodeNoteDraft { path, lines, text, agent, checked: None })
            }
            AgentNoteRequest::Change { id, text } => {
                require_text(&text)?;
                notes.change_of_agent(vault, &id, self.agent, Some(text))
            }
            AgentNoteRequest::Remove { id } => notes.change_of_agent(vault, &id, self.agent, None),
        }
    }

    fn require_lines(&self, path: &str, lines: Option<(u32, u32)>) -> Result<()> {
        let Some((start, end)) = lines else { return Ok(()) };
        let held = git_engine::working_line_count(self.worktree, path)?;
        let fits = held.is_some_and(|count| usize::try_from(end).is_ok_and(|end| end <= count));
        if start == 0 || start > end || !fits {
            return Err(rejected(TeamDocumentRejection::MalformedRecord));
        }
        Ok(())
    }
}
