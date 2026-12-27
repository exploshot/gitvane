use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

use rustix::fs::{FileType, Mode, OFlags, fstat, open, openat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use shared_errors::{Error, RepositoryConfigurationRejection as Rejection, Result};
use shared_types::repository_configuration::{
    ConfigurationRule, ConfigurationScope, RepositoryConfiguration, SkillReference,
    contains_raw_secret,
};
use shared_types::{AgentRunInput, BoundedText};
use store::SqlStore;

use crate::repository_scope::repository_identity_from_directory;

pub const SKILL_DIRECTORIES: [[&str; 2]; 2] = [[".gitvane", "skills"], [".claude", "skills"]];
pub const SKILL_FILE_NAME: &str = "SKILL.md";
pub const MAX_SKILL_FILE_BYTES: usize = 16 * 1024;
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
pub enum SkillState {
    Off,
    On,
    Changed,
    Missing,
    Refused,
}

impl SkillState {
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
    pub state: SkillState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryInstructions {
    pub rules: Vec<RepositoryRule>,
    pub skills: Vec<RepositorySkill>,
}

fn rejected(reason: Rejection) -> Error {
    Error::RepositoryConfiguration { reason }
}

fn refused_file() -> Error {
    rejected(Rejection::InvalidIdentifier { field: FIELD_SKILL })
}

fn stored(store: &SqlStore, common: &Path) -> Result<Option<RepositoryConfiguration>> {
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

fn step(
    found: std::result::Result<std::os::fd::OwnedFd, Errno>,
) -> Result<Option<std::os::fd::OwnedFd>> {
    match found {
        Ok(opened) => Ok(Some(opened)),
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err(refused_file()),
    }
}

fn skill_file(worktree: &Path, directory: [&str; 2], id: &str) -> Result<Option<String>> {
    let folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let Some(mut current) = step(open(worktree, folder, Mode::empty()))? else { return Ok(None) };
    for part in directory.into_iter().chain([id]) {
        let Some(next) = step(openat(&current, part, folder, Mode::empty()))? else {
            return Ok(None);
        };
        current = next;
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let Some(file) = step(openat(&current, SKILL_FILE_NAME, flags, Mode::empty()))? else {
        return Ok(None);
    };
    let stat = fstat(&file).map_err(|_| refused_file())?;
    if !FileType::from_raw_mode(stat.st_mode).is_file() {
        return Err(refused_file());
    }
    let mut content = String::new();
    File::from(file)
        .take(MAX_SKILL_FILE_BYTES as u64 + 1)
        .read_to_string(&mut content)
        .map_err(|_| refused_file())?;
    if content.len() > MAX_SKILL_FILE_BYTES || BoundedText::new(content.clone()).is_err() {
        return Err(refused_file());
    }
    Ok(Some(content))
}

fn skill_names(worktree: &Path, directory: [&str; 2]) -> Result<Vec<String>> {
    let folder = directory.into_iter().fold(worktree.to_path_buf(), |path, part| path.join(part));
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Vec::new());
        }
        Err(_) => return Err(refused_file()),
    };
    let mut names = Vec::new();
    for entry in entries {
        let name = entry.map_err(|_| refused_file())?.file_name();
        let Some(id) = name.to_str() else { continue };
        let reference = SkillReference { id: id.to_owned(), enabled: false, revision: None };
        if reference.validate().is_ok() {
            names.push(reference.id);
        }
    }
    Ok(names)
}

fn found_skills(worktree: &Path) -> Result<BTreeMap<String, RepositorySkill>> {
    let mut found = BTreeMap::new();
    for directory in SKILL_DIRECTORIES {
        for id in skill_names(worktree, directory)? {
            if found.contains_key(&id) {
                continue;
            }
            let path = format!("{}/{}/{id}/{SKILL_FILE_NAME}", directory[0], directory[1]);
            let (content, digest, state) = match skill_file(worktree, directory, &id) {
                Ok(None) => continue,
                Ok(Some(content)) => {
                    let digest = format!("{:x}", Sha256::digest(content.as_bytes()));
                    (content, Some(digest), SkillState::Off)
                }
                Err(Error::RepositoryConfiguration { .. }) => {
                    (String::new(), None, SkillState::Refused)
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

pub fn read(store: &SqlStore, common: &Path, worktree: &Path) -> Result<RepositoryInstructions> {
    let held = stored(store, common)?;
    let mut skills = found_skills(worktree)?;
    let mut rules = Vec::new();
    if let Some(held) = held {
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
                state: SkillState::Missing,
            });
            if let Some(digest) = &skill.digest {
                skill.state = if reference.revision.as_ref() == Some(digest) {
                    SkillState::On
                } else {
                    SkillState::Changed
                };
            }
        }
    }
    Ok(RepositoryInstructions { rules, skills: skills.into_values().collect() })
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
    if value.is_empty() {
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

pub fn apply(store: &SqlStore, common: &Path, wanted: &InstructionsChange) -> Result<()> {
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
        }
        Ok(())
    })
}

fn block(instructions: &RepositoryInstructions) -> String {
    let mut text = String::new();
    let rules: Vec<_> = instructions.rules.iter().filter(|rule| rule.enabled).collect();
    if !rules.is_empty() {
        text.push_str(RULES_HEADING);
        for rule in rules {
            text.push_str("\n- ");
            text.push_str(&rule.value);
        }
    }
    for skill in instructions.skills.iter().filter(|skill| skill.state == SkillState::On) {
        text.push_str(&format!("{SKILL_HEADING} {}:\n{}", skill.id, skill.content));
    }
    text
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
    let block = block(&read(store, common, worktree)?);
    if block.is_empty() {
        return Ok(input);
    }
    let instructions = BoundedText::new(format!("{own}{BLOCK_MARKER}{block}"))?;
    Ok(input.with_instructions(instructions))
}
