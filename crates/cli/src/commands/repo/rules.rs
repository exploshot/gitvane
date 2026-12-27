use crate::commands::history::require_terminal;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{REPOSITORY_PATH_NOT_UTF8, Target};
use clap::Subcommand;
use shared_errors::Error;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use workspace_runtime::repository_instructions::{
    self, InstructionsChange, RepositoryInstructions, SwitchState,
};

const RULES_LIST: &str = "repo.rules.list";
const RULES_ADD: &str = "repo.rules.add";
const RULES_SET: &str = "repo.rules.set";
const RULES_REMOVE: &str = "repo.rules.remove";
const SKILLS_LIST: &str = "repo.skills.list";
const SKILLS_SHOW: &str = "repo.skills.show";
const SKILLS_ON: &str = "repo.skills.on";
const SKILLS_OFF: &str = "repo.skills.off";
const CONFIRM_PROMPT: &str = "Type 'yes' to switch it on: ";
const CONFIRM_WORD: &str = "yes";
const CONFIRM_MAX_BYTES: u64 = 1024;
const NOT_CONFIRMED: &str = "not confirmed; nothing was switched on";
const NEEDS_TERMINAL: &str =
    "agents cannot change what they are told; changing rules or skills needs a terminal";
const NOTHING_TO_SET: &str = "name a new --text or --enabled";
const UNKNOWN_SKILL: &str = "no skill file with that name can be switched on";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RulesCommand {
    #[command(about = "List rules")]
    List,
    #[command(about = "Add a rule")]
    Add {
        #[arg(value_parser = crate::parse_text, help = "One sentence every agent run is told")]
        text: String,
        #[arg(long, value_parser = crate::parse_text, help = "Name of the rule")]
        id: Option<String>,
    },
    #[command(about = "Change a rule or switch it on or off")]
    Set {
        #[arg(value_parser = crate::parse_text, help = "Name of the rule")]
        id: String,
        #[arg(long, value_parser = crate::parse_text, help = "New sentence")]
        text: Option<String>,
        #[arg(long, help = "Whether new agent runs are told this rule")]
        enabled: Option<bool>,
    },
    #[command(about = "Remove a rule")]
    Remove {
        #[arg(value_parser = crate::parse_text, help = "Name of the rule")]
        id: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum SkillsCommand {
    #[command(about = "List skill files and whether they are on")]
    List,
    #[command(about = "Show a skill file")]
    Show {
        #[arg(value_parser = crate::parse_text, help = "Name of the skill")]
        id: String,
    },
    #[command(about = "Switch a skill on as its file reads now")]
    On {
        #[arg(value_parser = crate::parse_text, help = "Name of the skill")]
        id: String,
    },
    #[command(about = "Switch a skill off")]
    Off {
        #[arg(value_parser = crate::parse_text, help = "Name of the skill")]
        id: String,
    },
}

fn confirmed(shown: &str) -> Result<(), Failure> {
    require_terminal(NEEDS_TERMINAL)?;
    let failed = |error: io::Error| Error::Validation { reason: error.to_string() };
    let mut stderr = io::stderr().lock();
    writeln!(stderr, "{shown}").map_err(failed)?;
    write!(stderr, "{CONFIRM_PROMPT}").map_err(failed)?;
    stderr.flush().map_err(failed)?;
    let mut answer = String::new();
    io::stdin().lock().take(CONFIRM_MAX_BYTES).read_line(&mut answer).map_err(failed)?;
    if answer.trim() != CONFIRM_WORD {
        return Err(Error::Validation { reason: NOT_CONFIRMED.to_owned() }.into());
    }
    Ok(())
}

struct Repository {
    store: store::SqlStore,
    metadata: git_engine::RepositoryMetadata,
    root: PathBuf,
}

impl Repository {
    fn open(target: &Target) -> Result<Self, Failure> {
        let root = git_engine::discover_repository_root(target.local()?.path(), false)?;
        let path = root
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
        let metadata = git_engine::repository_metadata(path)?;
        let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
        Ok(Self { store, metadata, root })
    }

    fn read(&self) -> Result<RepositoryInstructions, Failure> {
        Ok(repository_instructions::read(&self.store, self.metadata.common(), &self.root)?)
    }

    fn change(&self, change: &InstructionsChange) -> Result<(), Failure> {
        require_terminal(NEEDS_TERMINAL)?;
        Ok(repository_instructions::apply(&self.store, self.metadata.common(), &self.root, change)?)
    }
}

fn rules_output(
    command: &'static str,
    instructions: &RepositoryInstructions,
) -> Result<Output, Failure> {
    let rows: Vec<serde_json::Value> = instructions
        .rules
        .iter()
        .map(|rule| {
            serde_json::json!({ "id": rule.id, "text": rule.value, "enabled": rule.enabled })
        })
        .collect();
    let text = instructions
        .rules
        .iter()
        .map(|rule| {
            let state = if rule.enabled { SwitchState::On } else { SwitchState::Off };
            format!("{} {} {}\n", rule.id, state.key(), rule.value)
        })
        .collect();
    Output::new(command, &rows, text)
}

fn skills_output(
    command: &'static str,
    instructions: &RepositoryInstructions,
) -> Result<Output, Failure> {
    let rows: Vec<serde_json::Value> = instructions
        .skills
        .iter()
        .map(|skill| {
            serde_json::json!({
                "id": skill.id,
                "path": skill.path,
                "summary": skill.summary,
                "state": skill.state.key(),
            })
        })
        .collect();
    let text = instructions
        .skills
        .iter()
        .map(|skill| {
            let path = skill.path.iter().map(String::as_str).collect::<String>();
            format!("{} {} {path}\n", skill.id, skill.state.key())
        })
        .collect();
    Output::new(command, &rows, text)
}

pub fn run_rules(command: RulesCommand, target: &Target) -> Result<Output, Failure> {
    let repository = Repository::open(target)?;
    let (name, change) = match command {
        RulesCommand::List => (RULES_LIST, None),
        RulesCommand::Add { text, id } => {
            (RULES_ADD, Some(InstructionsChange::AddRule { id, value: text }))
        }
        RulesCommand::Set { id, text, enabled } => {
            if text.is_none() && enabled.is_none() {
                return Err(Error::Validation { reason: NOTHING_TO_SET.to_owned() }.into());
            }
            (RULES_SET, Some(InstructionsChange::SetRule { id, value: text, enabled }))
        }
        RulesCommand::Remove { id } => (RULES_REMOVE, Some(InstructionsChange::RemoveRule { id })),
    };
    if let Some(change) = change {
        repository.change(&change)?;
    }
    rules_output(name, &repository.read()?)
}

pub fn run_skills(command: SkillsCommand, target: &Target) -> Result<Output, Failure> {
    let repository = Repository::open(target)?;
    let (name, change) = match command {
        SkillsCommand::List => (SKILLS_LIST, None),
        SkillsCommand::Show { id } => {
            let instructions = repository.read()?;
            let skill = instructions
                .skills
                .into_iter()
                .find(|skill| skill.id == id)
                .ok_or_else(|| Error::Validation { reason: UNKNOWN_SKILL.to_owned() })?;
            return Output::new(SKILLS_SHOW, &skill.content, skill.content.clone());
        }
        SkillsCommand::On { id } => {
            let unknown = || Error::Validation { reason: UNKNOWN_SKILL.to_owned() };
            let skill = repository
                .read()?
                .skills
                .into_iter()
                .find(|skill| skill.id == id)
                .ok_or_else(unknown)?;
            let shown_digest = Some(skill.digest.ok_or_else(unknown)?);
            let path = skill.path.iter().map(String::as_str).collect::<String>();
            confirmed(&format!("{path}\n\n{}", skill.content))?;
            (SKILLS_ON, Some(InstructionsChange::SwitchSkill { id, shown_digest }))
        }
        SkillsCommand::Off { id } => {
            let change = InstructionsChange::SwitchSkill { id, shown_digest: None };
            (SKILLS_OFF, Some(change))
        }
    };
    if let Some(change) = change {
        repository.change(&change)?;
    }
    skills_output(name, &repository.read()?)
}
