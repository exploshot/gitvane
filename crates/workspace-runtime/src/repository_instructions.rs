use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{Dir, FileType, Mode, OFlags, fstat, open, openat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use shared_errors::{Error, RepositoryConfigurationRejection as Rejection, Result};
use shared_types::agent_runtime::{MAX_AGENT_RUN_TEXT_BYTES, MAX_REPOSITORY_INSTRUCTION_BYTES};
use shared_types::repository_configuration::{
    ConfigurationRule, ConfigurationScope, RepositoryConfiguration, SkillReference,
    contains_raw_secret,
};
use shared_types::text_safety::hides_in_confirmed_text;
use shared_types::{AgentRunInput, BoundedText};
use store::SqlStore;

use crate::repository_scope::repository_identity_from_directory;
use crate::repository_servers::{self, RepositoryServer, ServerLaunch};

pub const SKILL_DIRECTORIES: [[&str; 2]; 2] = [[".gitvane", "skills"], [".claude", "skills"]];
pub const SKILL_FILE_NAME: &str = "SKILL.md";
pub const MAX_SKILL_FILE_BYTES: usize = 12 * 1024;
const MAX_SKILL_FOLDERS: usize = 128;
const MAX_SKILL_FOLDER_ENTRIES: usize = 1024;
const BYTES_PER_KIB: usize = 1024;
const RESERVED_RULE_PREFIX: &str = "gitvane-";
const RULE_NUMBER_PREFIX: &str = "rule-";
const BLOCK_MARKER: &str = "\n\n--- Added by GitVane from this repository's settings ---";
const RULES_HEADING: &str = "\n\nRules:";
const SKILL_HEADING: &str = "\n\nSkill";
const DESCRIPTION_KEY: &str = "description:";
const FRONT_MATTER_FENCE: &str = "---";
const MAX_SUMMARY_CHARS: usize = 160;
const FIELD_RULE_ID: &str = "rules.id";
const FIELD_RULE_VALUE: &str = "rules.value";
const FIELD_SKILL: &str = "skills.file";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryRule {
    pub id: String,
    pub value: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchState {
    Off,
    On,
    Changed,
    Missing,
    Refused,
}

impl SwitchState {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Changed => "changed",
            Self::Missing => "missing",
            Self::Refused => "refused",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositorySkill {
    pub id: String,
    pub path: Option<String>,
    pub summary: String,
    pub content: String,
    pub digest: Option<String>,
    pub state: SwitchState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryInstructions {
    pub rules: Vec<RepositoryRule>,
    pub skills: Vec<RepositorySkill>,
    pub servers: Vec<RepositoryServer>,
}

pub(crate) fn rejected(reason: Rejection) -> Error {
    Error::RepositoryConfiguration { reason }
}

fn refused_file() -> Error {
    rejected(Rejection::InvalidIdentifier { field: FIELD_SKILL })
}

pub(crate) fn stored(store: &SqlStore, common: &Path) -> Result<Option<RepositoryConfiguration>> {
    let identity = repository_identity_from_directory(common)?;
    store::repository_configuration(store, identity.as_str())
}

fn own_rule(rule: &ConfigurationRule) -> bool {
    !rule.id.starts_with(RESERVED_RULE_PREFIX)
}

fn summary(content: &str) -> String {
    let mut lines = content.lines().map(str::trim).peekable();
    let fenced = lines.next_if_eq(&FRONT_MATTER_FENCE).is_some();
    let described = lines.clone().take_while(|line| !fenced || *line != FRONT_MATTER_FENCE);
    let line = described
        .clone()
        .find_map(|line| line.strip_prefix(DESCRIPTION_KEY))
        .or_else(|| lines.find(|line| !line.is_empty() && *line != FRONT_MATTER_FENCE));
    match line {
        Some(line) => {
            line.trim().trim_start_matches('#').trim().chars().take(MAX_SUMMARY_CHARS).collect()
        }
        None => String::new(),
    }
}

fn step(found: std::result::Result<OwnedFd, Errno>) -> Result<Option<OwnedFd>> {
    match found {
        Ok(opened) => Ok(Some(opened)),
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err(refused_file()),
    }
}

fn folder(worktree: &Path, directories: &[&str]) -> Result<Option<OwnedFd>> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let Some(mut current) = step(open(worktree, flags, Mode::empty()))? else { return Ok(None) };
    for part in directories {
        let Some(next) = step(openat(&current, *part, flags, Mode::empty()))? else {
            return Ok(None);
        };
        current = next;
    }
    Ok(Some(current))
}

pub(crate) fn repository_file(
    worktree: &Path,
    directories: &[&str],
    name: &str,
    max_bytes: usize,
) -> Result<Option<String>> {
    let Some(current) = folder(worktree, directories)? else { return Ok(None) };
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let Some(file) = step(openat(&current, name, flags, Mode::empty()))? else {
        return Ok(None);
    };
    let stat = fstat(&file).map_err(|_| refused_file())?;
    if !FileType::from_raw_mode(stat.st_mode).is_file() {
        return Err(refused_file());
    }
    let mut content = String::new();
    File::from(file)
        .take(max_bytes as u64 + 1)
        .read_to_string(&mut content)
        .map_err(|_| refused_file())?;
    if content.len() > max_bytes {
        return Err(refused_file());
    }
    Ok(Some(content))
}

fn skill_file(worktree: &Path, directory: [&str; 2], id: &str) -> Result<Option<String>> {
    let parts = [directory[0], directory[1], id];
    let content = repository_file(worktree, &parts, SKILL_FILE_NAME, MAX_SKILL_FILE_BYTES)?;
    match content {
        Some(content)
            if content.chars().any(hides_in_confirmed_text)
                || BoundedText::new(content.clone()).is_err() =>
        {
            Err(refused_file())
        }
        content => Ok(content),
    }
}

fn skill_names(worktree: &Path, directory: [&str; 2]) -> Result<(Vec<String>, bool)> {
    let mut names = Vec::new();
    let Some(handle) = folder(worktree, &directory)? else { return Ok((names, false)) };
    let entries = Dir::read_from(&handle).map_err(|_| refused_file())?;
    for (seen, entry) in entries.enumerate() {
        if seen >= MAX_SKILL_FOLDER_ENTRIES || names.len() >= MAX_SKILL_FOLDERS {
            return Ok((names, true));
        }
        let entry = entry.map_err(|_| refused_file())?;
        let Ok(id) = entry.file_name().to_str() else { continue };
        let reference = SkillReference { id: id.to_owned(), enabled: false, revision: None };
        if reference.validate().is_ok() {
            names.push(reference.id);
        }
    }
    Ok((names, false))
}

fn content_digest(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

fn unusable_folder(directory: [&str; 2]) -> RepositorySkill {
    let id = directory.join("/");
    RepositorySkill {
        path: Some(id.clone()),
        id,
        summary: String::new(),
        content: String::new(),
        digest: None,
        state: SwitchState::Refused,
    }
}

fn found_skills(worktree: &Path) -> Result<BTreeMap<String, RepositorySkill>> {
    let mut found = BTreeMap::new();
    for directory in SKILL_DIRECTORIES {
        let (names, incomplete) = match skill_names(worktree, directory) {
            Ok(listed) => listed,
            Err(Error::RepositoryConfiguration { .. }) => (Vec::new(), true),
            Err(error) => return Err(error),
        };
        if incomplete {
            let entry = unusable_folder(directory);
            found.insert(entry.id.clone(), entry);
        }
        for id in names {
            if found.contains_key(&id) {
                continue;
            }
            let path = format!("{}/{}/{id}/{SKILL_FILE_NAME}", directory[0], directory[1]);
            let (content, digest, state) = match skill_file(worktree, directory, &id) {
                Ok(None) => continue,
                Ok(Some(content)) => {
                    let digest = content_digest(&content);
                    (content, Some(digest), SwitchState::Off)
                }
                Err(Error::RepositoryConfiguration { .. }) => {
                    (String::new(), None, SwitchState::Refused)
                }
                Err(error) => return Err(error),
            };
            found.insert(
                id.clone(),
                RepositorySkill {
                    id,
                    path: Some(path),
                    summary: summary(&content),
                    content,
                    digest,
                    state,
                },
            );
        }
    }
    Ok(found)
}

fn confirmed_content(worktree: &Path, reference: &SkillReference) -> Result<Option<String>> {
    for directory in SKILL_DIRECTORIES {
        match skill_file(worktree, directory, &reference.id) {
            Ok(Some(content)) => {
                let confirmed = reference.revision.as_ref() == Some(&content_digest(&content));
                return Ok(confirmed.then_some(content));
            }
            Ok(None) => {}
            Err(Error::RepositoryConfiguration { .. }) => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

pub fn read(store: &SqlStore, common: &Path, worktree: &Path) -> Result<RepositoryInstructions> {
    let held = stored(store, common)?;
    let mut skills = found_skills(worktree)?;
    let held_rules: &[ConfigurationRule] = match &held {
        Some(held) => held.rules(),
        None => &[],
    };
    let servers = repository_servers::found(held_rules, common, worktree)?;
    let mut rules = Vec::new();
    if let Some(held) = &held {
        rules = held
            .rules()
            .iter()
            .filter(|rule| own_rule(rule))
            .map(|rule| RepositoryRule {
                id: rule.id.clone(),
                value: rule.value.clone(),
                enabled: rule.enabled,
            })
            .collect();
        for reference in held.skills().iter().filter(|reference| reference.enabled) {
            let skill = skills.entry(reference.id.clone()).or_insert_with(|| RepositorySkill {
                id: reference.id.clone(),
                path: None,
                summary: String::new(),
                content: String::new(),
                digest: None,
                state: SwitchState::Missing,
            });
            if let Some(digest) = &skill.digest {
                skill.state = if reference.revision.as_ref() == Some(digest) {
                    SwitchState::On
                } else {
                    SwitchState::Changed
                };
            }
        }
    }
    Ok(RepositoryInstructions { rules, skills: skills.into_values().collect(), servers })
}

fn change(
    store: &SqlStore,
    common: &Path,
    edit: impl Fn(&mut Vec<ConfigurationRule>, &mut Vec<SkillReference>) -> Result<()>,
) -> Result<()> {
    let identity = repository_identity_from_directory(common)?;
    store::update_repository_configuration(store, identity.as_str(), |current| {
        let mut rules = current.rules().to_vec();
        let mut skills = current.skills().to_vec();
        edit(&mut rules, &mut skills)?;
        RepositoryConfiguration::new_with_servers(
            ConfigurationScope::Repository,
            rules,
            skills,
            current.mcp_policy().clone(),
            current.mcp_servers().to_vec(),
        )
        .map_err(rejected)
    })
}

fn checked_value(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().any(hides_in_confirmed_text) {
        return Err(rejected(Rejection::InvalidIdentifier { field: FIELD_RULE_VALUE }));
    }
    if contains_raw_secret(value) {
        return Err(rejected(Rejection::SecretValue { field: FIELD_RULE_VALUE }));
    }
    Ok(value.to_owned())
}

fn position(rules: &[ConfigurationRule], id: &str) -> Result<usize> {
    rules
        .iter()
        .position(|rule| own_rule(rule) && rule.id == id)
        .ok_or_else(|| rejected(Rejection::InvalidIdentifier { field: FIELD_RULE_ID }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstructionsChange {
    AddRule { id: Option<String>, value: String },
    SetRule { id: String, value: Option<String>, enabled: Option<bool> },
    RemoveRule { id: String },
    SwitchSkill { id: String, shown_digest: Option<String> },
    AddServer { name: String, launch: ServerLaunch },
    SetServer { name: String, launch: ServerLaunch },
    RemoveServer { name: String },
    SwitchServer { name: String, shown_digest: Option<String> },
}

impl InstructionsChange {
    const fn adds_text(&self) -> bool {
        match self {
            Self::AddRule { .. } => true,
            Self::SetRule { enabled, .. } => !matches!(enabled, Some(false)),
            Self::SwitchSkill { shown_digest, .. } => shown_digest.is_some(),
            Self::RemoveRule { .. }
            | Self::AddServer { .. }
            | Self::SetServer { .. }
            | Self::RemoveServer { .. }
            | Self::SwitchServer { .. } => false,
        }
    }
}

fn free_id(rules: &[ConfigurationRule]) -> String {
    let mut number = rules.len();
    loop {
        number += 1;
        let id = format!("{RULE_NUMBER_PREFIX}{number}");
        if rules.iter().all(|rule| rule.id != id) {
            return id;
        }
    }
}

pub fn apply(
    store: &SqlStore,
    common: &Path,
    worktree: &Path,
    wanted: &InstructionsChange,
) -> Result<()> {
    change(store, common, |rules, skills| {
        match wanted {
            InstructionsChange::AddRule { id, value } => {
                let id = match id {
                    Some(id) => id.clone(),
                    None => free_id(rules),
                };
                let rule = ConfigurationRule { id, enabled: true, value: checked_value(value)? };
                if !own_rule(&rule) {
                    return Err(rejected(Rejection::InvalidIdentifier { field: FIELD_RULE_ID }));
                }
                rules.push(rule);
            }
            InstructionsChange::SetRule { id, value, enabled } => {
                let index = position(rules, id)?;
                if let Some(value) = value {
                    rules[index].value = checked_value(value)?;
                }
                if let Some(enabled) = enabled {
                    rules[index].enabled = *enabled;
                }
            }
            InstructionsChange::RemoveRule { id } => {
                let index = position(rules, id)?;
                rules.remove(index);
            }
            InstructionsChange::SwitchSkill { id, shown_digest } => {
                skills.retain(|reference| &reference.id != id);
                if let Some(digest) = shown_digest {
                    skills.push(SkillReference {
                        id: id.clone(),
                        enabled: true,
                        revision: Some(digest.clone()),
                    });
                }
            }
            InstructionsChange::AddServer { name, launch } => {
                repository_servers::checked_places(launch, common, worktree)?;
                repository_servers::add(rules, name, launch)?;
            }
            InstructionsChange::SetServer { name, launch } => {
                repository_servers::checked_places(launch, common, worktree)?;
                repository_servers::set(rules, name, launch)?;
            }
            InstructionsChange::RemoveServer { name } => {
                repository_servers::remove(rules, name)?;
            }
            InstructionsChange::SwitchServer { name, shown_digest } => {
                repository_servers::switch(rules, name, shown_digest.as_ref())?;
            }
        }
        if wanted.adds_text() {
            let added = added_text(rules, skills, worktree)?;
            if BLOCK_MARKER.len() + added.len() > MAX_REPOSITORY_INSTRUCTION_BYTES {
                let max_kib = MAX_REPOSITORY_INSTRUCTION_BYTES / BYTES_PER_KIB;
                return Err(rejected(Rejection::AddedTextTooLarge { max_kib }));
            }
        }
        Ok(())
    })
}

fn added_text(
    rules: &[ConfigurationRule],
    skills: &[SkillReference],
    worktree: &Path,
) -> Result<String> {
    let mut text = String::new();
    let rules: Vec<_> = rules.iter().filter(|rule| own_rule(rule) && rule.enabled).collect();
    if !rules.is_empty() {
        text.push_str(RULES_HEADING);
        for rule in rules {
            text.push_str("\n- ");
            text.push_str(&rule.value);
        }
    }
    for reference in skills.iter().filter(|reference| reference.enabled) {
        if let Some(content) = confirmed_content(worktree, reference)? {
            text.push_str(&format!("{SKILL_HEADING} {}:\n{content}", reference.id));
        }
    }
    Ok(text)
}

pub(crate) fn added_bytes(store: &SqlStore, common: &Path, worktree: &Path) -> Result<usize> {
    let added = match stored(store, common)? {
        Some(held) => added_text(held.rules(), held.skills(), worktree)?,
        None => String::new(),
    };
    Ok(if added.is_empty() { 0 } else { BLOCK_MARKER.len() + added.len() })
}

fn without_block(instructions: &str) -> &str {
    match instructions.split_once(BLOCK_MARKER) {
        Some((own, _)) => own,
        None => instructions,
    }
}

pub fn applied(
    store: &SqlStore,
    common: &Path,
    worktree: &Path,
    input: AgentRunInput,
    earlier: Option<&AgentRunInput>,
) -> Result<AgentRunInput> {
    let own = without_block(input.instructions().as_str());
    if let Some(earlier) = earlier {
        let repeated = without_block(earlier.instructions().as_str()) == own;
        return Ok(if repeated {
            input.with_instructions(earlier.instructions().clone())
        } else {
            input
        });
    }
    let added = match stored(store, common)? {
        Some(held) => added_text(held.rules(), held.skills(), worktree)?,
        None => String::new(),
    };
    let text =
        if added.is_empty() { own.to_owned() } else { format!("{own}{BLOCK_MARKER}{added}") };
    if !added.is_empty() && text.len() > MAX_AGENT_RUN_TEXT_BYTES {
        let max_kib = MAX_AGENT_RUN_TEXT_BYTES / BYTES_PER_KIB;
        return Err(rejected(Rejection::NoRoomForAddedText { max_kib }));
    }
    let instructions = BoundedText::new(text)?;
    Ok(input.with_instructions(instructions))
}
