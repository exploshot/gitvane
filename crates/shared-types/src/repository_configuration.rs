use serde::{Deserialize, Serialize};
use shared_errors::RepositoryConfigurationRejection as Rejection;
use specta::Type;

pub const REPOSITORY_CONFIGURATION_SCHEMA_VERSION: u16 = 1;
pub const MAX_IDENTIFIER_BYTES: usize = 128;
pub const MAX_BRANCH_PATTERN_BYTES: usize = 256;
pub const MAX_BRANCH_PATTERN_WILDCARDS: usize = 4;
pub const MAX_BRANCH_NAME_BYTES: usize = 256;
pub const MAX_RULE_VALUE_BYTES: usize = 4096;
pub const MAX_REVISION_BYTES: usize = 64;
pub const MAX_RULES: usize = 128;
pub const MAX_SKILLS: usize = 128;
pub const MAX_MCP_ENTRIES: usize = 256;
pub const MAX_CONFIGURATION_LAYERS: usize = 64;
pub const SCOPE_KEY_SEPARATOR: char = '\u{1f}';

const IDENTIFIER_EXTRA_BYTES: &[u8] = b"._-";
const BRANCH_PATTERN_FORBIDDEN_BYTES: &[u8] = b"~^:?[\\";
const WILDCARD_BYTE: u8 = b'*';
const BRANCH_PATTERN_SEPARATOR: u8 = b'/';
const BRANCH_PATTERN_DOT: u8 = b'.';
const BRANCH_PATTERN_LEADING_DASH: u8 = b'-';
const SCOPE_TAG_REPOSITORY: &str = "repository";
const SCOPE_TAG_BRANCH_PATTERN: &str = "branch_pattern";
const SCOPE_TAG_WORKTREE: &str = "worktree";
const FIELD_RULE_ID: &str = "rules.id";
const FIELD_RULE_VALUE: &str = "rules.value";
const FIELD_SKILL_ID: &str = "skills.id";
const FIELD_SKILL_REVISION: &str = "skills.revision";
const FIELD_MCP_SERVER: &str = "mcpPolicy.entries.server";
const FIELD_MCP_TOOL: &str = "mcpPolicy.entries.tool";
const FIELD_WORKTREE_IDENTITY: &str = "scope.worktreeIdentity";
const FIELD_RULES: &str = "rules";
const FIELD_SKILLS: &str = "skills";
const FIELD_MCP_ENTRIES: &str = "mcpPolicy.entries";
const FIELD_LAYERS: &str = "layers";
const FIELD_BRANCH_NAME: &str = "branchName";

const SPECIFICITY_REPOSITORY: u8 = 0;
const SPECIFICITY_BRANCH_PATTERN: u8 = 1;
const SPECIFICITY_WORKTREE: u8 = 2;

type Result<T> = std::result::Result<T, Rejection>;

fn valid_identifier(value: &str, field: &'static str) -> Result<()> {
    let bytes = value.as_bytes();
    let head_is_alphanumeric = bytes.first().is_some_and(u8::is_ascii_alphanumeric);
    let body_is_allowed = bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || IDENTIFIER_EXTRA_BYTES.contains(byte));
    if bytes.len() > MAX_IDENTIFIER_BYTES || !head_is_alphanumeric || !body_is_allowed {
        return Err(Rejection::InvalidIdentifier { field });
    }
    Ok(())
}

fn valid_bounded_text(value: &str, field: &'static str, max_bytes: usize) -> Result<()> {
    if value.len() > max_bytes || value.chars().any(char::is_control) {
        return Err(Rejection::ValueTooLarge { field });
    }
    Ok(())
}

pub fn valid_branch_pattern(pattern: &str) -> Result<()> {
    let bytes = pattern.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_BRANCH_PATTERN_BYTES {
        return Err(Rejection::InvalidBranchPattern);
    }
    let wildcards = bytes.iter().filter(|byte| **byte == WILDCARD_BYTE).count();
    if wildcards > MAX_BRANCH_PATTERN_WILDCARDS {
        return Err(Rejection::InvalidBranchPattern);
    }
    let allowed = bytes
        .iter()
        .all(|byte| byte.is_ascii_graphic() && !BRANCH_PATTERN_FORBIDDEN_BYTES.contains(byte));
    let edges_rejected = bytes.first() == Some(&BRANCH_PATTERN_SEPARATOR)
        || bytes.last() == Some(&BRANCH_PATTERN_SEPARATOR)
        || bytes.first() == Some(&BRANCH_PATTERN_LEADING_DASH);
    let repeats = bytes.windows(2).any(|pair| {
        pair == [BRANCH_PATTERN_DOT, BRANCH_PATTERN_DOT]
            || pair == [BRANCH_PATTERN_SEPARATOR, BRANCH_PATTERN_SEPARATOR]
    });
    if !allowed || edges_rejected || repeats {
        return Err(Rejection::InvalidBranchPattern);
    }
    Ok(())
}

fn valid_branch_name(branch: &str) -> Result<()> {
    if branch.is_empty()
        || branch.len() > MAX_BRANCH_NAME_BYTES
        || branch.bytes().any(|byte| !byte.is_ascii_graphic())
    {
        return Err(Rejection::ValueTooLarge { field: FIELD_BRANCH_NAME });
    }
    Ok(())
}

pub fn branch_pattern_matches(pattern: &str, branch: &str) -> bool {
    let pattern = pattern.as_bytes();
    let branch = branch.as_bytes();
    let mut pattern_index = 0;
    let mut branch_index = 0;
    let mut wildcard_pattern: Option<usize> = None;
    let mut wildcard_branch = 0;
    while branch_index < branch.len() {
        let matched =
            pattern_index < pattern.len() && pattern[pattern_index] == branch[branch_index];
        if matched {
            pattern_index += 1;
            branch_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == WILDCARD_BYTE {
            wildcard_pattern = Some(pattern_index);
            wildcard_branch = branch_index;
            pattern_index += 1;
        } else if let Some(resume) = wildcard_pattern {
            pattern_index = resume + 1;
            wildcard_branch += 1;
            branch_index = wildcard_branch;
        } else {
            return false;
        }
    }
    pattern[pattern_index..].iter().all(|byte| *byte == WILDCARD_BYTE)
}

fn literal_prefix_length(pattern: &str) -> usize {
    pattern.as_bytes().iter().take_while(|byte| **byte != WILDCARD_BYTE).count()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConfigurationScope {
    Repository,
    BranchPattern {
        pattern: String,
    },
    Worktree {
        #[serde(rename = "worktree_identity")]
        worktree_identity: String,
    },
}

impl ConfigurationScope {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Repository => Ok(()),
            Self::BranchPattern { pattern } => valid_branch_pattern(pattern),
            Self::Worktree { worktree_identity } => {
                if worktree_identity.is_empty()
                    || worktree_identity.len() > MAX_IDENTIFIER_BYTES
                    || worktree_identity.bytes().any(|byte| !byte.is_ascii_graphic())
                {
                    return Err(Rejection::InvalidIdentifier { field: FIELD_WORKTREE_IDENTITY });
                }
                Ok(())
            }
        }
    }

    pub fn scope_key(&self) -> String {
        let separator = SCOPE_KEY_SEPARATOR;
        match self {
            Self::Repository => SCOPE_TAG_REPOSITORY.to_owned(),
            Self::BranchPattern { pattern } => {
                format!("{SCOPE_TAG_BRANCH_PATTERN}{separator}{pattern}")
            }
            Self::Worktree { worktree_identity } => {
                format!("{SCOPE_TAG_WORKTREE}{separator}{worktree_identity}")
            }
        }
    }

    fn ordering_key(&self) -> (u8, usize, String) {
        match self {
            Self::Repository => (SPECIFICITY_REPOSITORY, 0, String::new()),
            Self::BranchPattern { pattern } => {
                (SPECIFICITY_BRANCH_PATTERN, literal_prefix_length(pattern), pattern.clone())
            }
            Self::Worktree { worktree_identity } => {
                (SPECIFICITY_WORKTREE, worktree_identity.len(), worktree_identity.clone())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigurationRule {
    pub id: String,
    pub enabled: bool,
    pub value: String,
}

impl ConfigurationRule {
    pub fn validate(&self) -> Result<()> {
        valid_identifier(&self.id, FIELD_RULE_ID)?;
        valid_bounded_text(&self.value, FIELD_RULE_VALUE, MAX_RULE_VALUE_BYTES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillReference {
    pub id: String,
    pub enabled: bool,
    pub revision: Option<String>,
}

impl SkillReference {
    pub fn validate(&self) -> Result<()> {
        valid_identifier(&self.id, FIELD_SKILL_ID)?;
        match &self.revision {
            Some(revision) => {
                valid_identifier(revision, FIELD_SKILL_REVISION)?;
                valid_bounded_text(revision, FIELD_SKILL_REVISION, MAX_REVISION_BYTES)
            }
            None => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum McpDecision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpPolicyEntry {
    pub server: String,
    pub tool: String,
    pub decision: McpDecision,
}

impl McpPolicyEntry {
    pub fn validate(&self) -> Result<()> {
        if self.server.as_bytes().contains(&WILDCARD_BYTE)
            || self.tool.as_bytes().contains(&WILDCARD_BYTE)
        {
            return Err(Rejection::McpWildcardRejected);
        }
        valid_identifier(&self.server, FIELD_MCP_SERVER)?;
        valid_identifier(&self.tool, FIELD_MCP_TOOL)
    }

    fn selector(&self) -> (String, String) {
        (self.server.clone(), self.tool.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpPolicy {
    pub default_decision: McpDecision,
    pub entries: Vec<McpPolicyEntry>,
}

impl Default for McpPolicy {
    fn default() -> Self {
        Self { default_decision: McpDecision::Deny, entries: Vec::new() }
    }
}

impl McpPolicy {
    pub fn validate(&self) -> Result<()> {
        if self.default_decision != McpDecision::Deny {
            return Err(Rejection::McpDefaultMustDeny);
        }
        if self.entries.len() > MAX_MCP_ENTRIES {
            return Err(Rejection::TooManyEntries {
                field: FIELD_MCP_ENTRIES,
                count: self.entries.len(),
                max: MAX_MCP_ENTRIES,
            });
        }
        for (index, entry) in self.entries.iter().enumerate() {
            entry.validate()?;
            if self.entries[..index].iter().any(|earlier| earlier.selector() == entry.selector()) {
                return Err(Rejection::DuplicateEntry { field: FIELD_MCP_ENTRIES });
            }
        }
        Ok(())
    }

    pub fn permits(&self, server: &str, tool: &str) -> bool {
        self.entries.iter().any(|entry| {
            entry.decision == McpDecision::Allow && entry.server == server && entry.tool == tool
        }) && !self.entries.iter().any(|entry| {
            entry.decision == McpDecision::Deny && entry.server == server && entry.tool == tool
        })
    }
}

fn validate_rules(rules: &[ConfigurationRule]) -> Result<()> {
    if rules.len() > MAX_RULES {
        return Err(Rejection::TooManyEntries {
            field: FIELD_RULES,
            count: rules.len(),
            max: MAX_RULES,
        });
    }
    for (index, rule) in rules.iter().enumerate() {
        rule.validate()?;
        if rules[..index].iter().any(|earlier| earlier.id == rule.id) {
            return Err(Rejection::DuplicateEntry { field: FIELD_RULES });
        }
    }
    Ok(())
}

fn validate_skills(skills: &[SkillReference]) -> Result<()> {
    if skills.len() > MAX_SKILLS {
        return Err(Rejection::TooManyEntries {
            field: FIELD_SKILLS,
            count: skills.len(),
            max: MAX_SKILLS,
        });
    }
    for (index, skill) in skills.iter().enumerate() {
        skill.validate()?;
        if skills[..index].iter().any(|earlier| earlier.id == skill.id) {
            return Err(Rejection::DuplicateEntry { field: FIELD_SKILLS });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", try_from = "WireRepositoryConfiguration")]
pub struct RepositoryConfiguration {
    schema_version: u16,
    scope: ConfigurationScope,
    rules: Vec<ConfigurationRule>,
    skills: Vec<SkillReference>,
    mcp_policy: McpPolicy,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireRepositoryConfiguration {
    schema_version: u16,
    scope: ConfigurationScope,
    rules: Vec<ConfigurationRule>,
    skills: Vec<SkillReference>,
    mcp_policy: McpPolicy,
}

impl TryFrom<WireRepositoryConfiguration> for RepositoryConfiguration {
    type Error = Rejection;
    fn try_from(wire: WireRepositoryConfiguration) -> Result<Self> {
        if wire.schema_version != REPOSITORY_CONFIGURATION_SCHEMA_VERSION {
            return Err(Rejection::UnsupportedSchemaVersion {
                found: wire.schema_version,
                expected: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
            });
        }
        wire.scope.validate()?;
        validate_rules(&wire.rules)?;
        validate_skills(&wire.skills)?;
        wire.mcp_policy.validate()?;
        Ok(Self {
            schema_version: wire.schema_version,
            scope: wire.scope,
            rules: wire.rules,
            skills: wire.skills,
            mcp_policy: wire.mcp_policy,
        })
    }
}

impl RepositoryConfiguration {
    pub fn new(
        scope: ConfigurationScope,
        rules: Vec<ConfigurationRule>,
        skills: Vec<SkillReference>,
        mcp_policy: McpPolicy,
    ) -> Result<Self> {
        Self::try_from(WireRepositoryConfiguration {
            schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
            scope,
            rules,
            skills,
            mcp_policy,
        })
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != REPOSITORY_CONFIGURATION_SCHEMA_VERSION {
            return Err(Rejection::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
            });
        }
        self.scope.validate()?;
        validate_rules(&self.rules)?;
        validate_skills(&self.skills)?;
        self.mcp_policy.validate()
    }

    pub fn schema_version(&self) -> u16 {
        self.schema_version
    }

    pub fn scope(&self) -> &ConfigurationScope {
        &self.scope
    }

    pub fn scope_key(&self) -> String {
        self.scope.scope_key()
    }

    pub fn rules(&self) -> &[ConfigurationRule] {
        &self.rules
    }

    pub fn skills(&self) -> &[SkillReference] {
        &self.skills
    }

    pub fn mcp_policy(&self) -> &McpPolicy {
        &self.mcp_policy
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolutionContext {
    pub branch_name: Option<String>,
    pub worktree_identity: Option<String>,
}

impl ResolutionContext {
    pub fn validate(&self) -> Result<()> {
        if let Some(branch) = &self.branch_name {
            valid_branch_name(branch)?;
        }
        if let Some(identity) = &self.worktree_identity {
            valid_bounded_text(identity, FIELD_WORKTREE_IDENTITY, MAX_IDENTIFIER_BYTES)?;
        }
        Ok(())
    }

    fn selects(&self, scope: &ConfigurationScope) -> bool {
        match scope {
            ConfigurationScope::Repository => true,
            ConfigurationScope::BranchPattern { pattern } => self
                .branch_name
                .as_deref()
                .is_some_and(|branch| branch_pattern_matches(pattern, branch)),
            ConfigurationScope::Worktree { worktree_identity } => {
                self.worktree_identity.as_deref() == Some(worktree_identity.as_str())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EffectiveConfiguration {
    pub schema_version: u16,
    pub applied_scopes: Vec<ConfigurationScope>,
    pub rules: Vec<ConfigurationRule>,
    pub skills: Vec<SkillReference>,
    pub mcp_policy: McpPolicy,
}

impl EffectiveConfiguration {
    pub fn permits(&self, server: &str, tool: &str) -> bool {
        self.mcp_policy.permits(server, tool)
    }
}

fn merge_rules(target: &mut Vec<ConfigurationRule>, incoming: &[ConfigurationRule]) {
    for rule in incoming {
        match target.iter_mut().find(|existing| existing.id == rule.id) {
            Some(existing) => *existing = rule.clone(),
            None => target.push(rule.clone()),
        }
    }
}

fn merge_skills(target: &mut Vec<SkillReference>, incoming: &[SkillReference]) {
    for skill in incoming {
        match target.iter_mut().find(|existing| existing.id == skill.id) {
            Some(existing) => *existing = skill.clone(),
            None => target.push(skill.clone()),
        }
    }
}

fn merge_mcp_entries(target: &mut Vec<McpPolicyEntry>, incoming: &[McpPolicyEntry]) {
    for entry in incoming {
        match target.iter_mut().find(|existing| existing.selector() == entry.selector()) {
            Some(existing) => {
                if existing.decision == McpDecision::Allow {
                    existing.decision = entry.decision;
                }
            }
            None => target.push(entry.clone()),
        }
    }
}

pub fn resolve_configuration(
    layers: &[RepositoryConfiguration],
    context: &ResolutionContext,
) -> Result<EffectiveConfiguration> {
    if layers.len() > MAX_CONFIGURATION_LAYERS {
        return Err(Rejection::TooManyEntries {
            field: FIELD_LAYERS,
            count: layers.len(),
            max: MAX_CONFIGURATION_LAYERS,
        });
    }
    context.validate()?;
    for (index, layer) in layers.iter().enumerate() {
        layer.validate()?;
        if layers[..index].iter().any(|earlier| earlier.scope_key() == layer.scope_key()) {
            return Err(Rejection::DuplicateScope);
        }
    }

    let mut applicable: Vec<&RepositoryConfiguration> =
        layers.iter().filter(|layer| context.selects(layer.scope())).collect();
    applicable.sort_by_key(|layer| layer.scope().ordering_key());

    let mut effective = EffectiveConfiguration {
        schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        applied_scopes: Vec::new(),
        rules: Vec::new(),
        skills: Vec::new(),
        mcp_policy: McpPolicy::default(),
    };
    for layer in applicable {
        effective.applied_scopes.push(layer.scope().clone());
        merge_rules(&mut effective.rules, layer.rules());
        merge_skills(&mut effective.skills, layer.skills());
        merge_mcp_entries(&mut effective.mcp_policy.entries, layer.mcp_policy().entries.as_slice());
    }
    effective.rules.sort_by(|left, right| left.id.cmp(&right.id));
    effective.skills.sort_by(|left, right| left.id.cmp(&right.id));
    effective.mcp_policy.entries.sort_by_key(|left| left.selector());
    effective.mcp_policy.validate()?;
    Ok(effective)
}
