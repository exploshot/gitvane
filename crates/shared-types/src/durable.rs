#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceDensity {
    #[default]
    Comfortable,
    Compact,
    Spacious,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppearanceTheme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppearanceAccent {
    #[default]
    Violet,
    Blue,
    Teal,
    Rose,
    Amber,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyntaxScheme {
    #[default]
    Classic,
    Vivid,
    Muted,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContentWidth {
    #[default]
    Fluid,
    Readable,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffLayout {
    #[default]
    Unified,
    Split,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffScope {
    #[default]
    PerFile,
    Scrolling,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AfterReviewSubmit {
    #[default]
    OpenNext,
    Close,
    KeepOpen,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphHoverLineage {
    #[default]
    Ancestors,
    Descendants,
    Both,
    Off,
}

pub const MIN_UI_FONT_SIZE_PX: u8 = 12;
pub const MAX_UI_FONT_SIZE_PX: u8 = 18;
pub const DEFAULT_UI_FONT_SIZE_PX: u8 = 13;
pub const MIN_INTERFACE_SCALE_PERCENT: u16 = 80;
pub const MAX_INTERFACE_SCALE_PERCENT: u16 = 200;
pub const DEFAULT_INTERFACE_SCALE_PERCENT: u16 = 100;
pub const INTERFACE_SCALE_STEP_PERCENT: u16 = 10;

const fn default_ui_font_size_px() -> u8 {
    DEFAULT_UI_FONT_SIZE_PX
}

const fn default_interface_scale_percent() -> u16 {
    DEFAULT_INTERFACE_SCALE_PERCENT
}

fn is_true(value: &bool) -> bool {
    *value
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LanguageChoice {
    #[default]
    System,
    En,
    De,
}

impl LanguageChoice {
    fn is_system(&self) -> bool {
        *self == Self::System
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct GeneralSettings {
    pub restore_session_on_launch: bool,
    #[serde(skip_serializing_if = "is_true")]
    pub ask_before_multiline_paste: bool,
    #[serde(skip_serializing_if = "LanguageChoice::is_system")]
    pub language: LanguageChoice,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            restore_session_on_launch: false,
            ask_before_multiline_paste: true,
            language: LanguageChoice::System,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AppearanceSettings {
    pub density: SurfaceDensity,
    pub theme: AppearanceTheme,
    pub accent: AppearanceAccent,
    pub syntax_scheme: SyntaxScheme,
    pub syntax_colors: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_ui_font_size_px")]
    pub font_size_px: u8,
    #[serde(default = "default_interface_scale_percent")]
    pub scale_percent: u16,
    pub content_width: ContentWidth,
    pub graph_hover_lineage: GraphHoverLineage,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mark_agent_commits: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            density: SurfaceDensity::default(),
            theme: AppearanceTheme::default(),
            accent: AppearanceAccent::default(),
            syntax_scheme: SyntaxScheme::default(),
            syntax_colors: std::collections::BTreeMap::new(),
            font_size_px: DEFAULT_UI_FONT_SIZE_PX,
            scale_percent: DEFAULT_INTERFACE_SCALE_PERCENT,
            content_width: ContentWidth::default(),
            graph_hover_lineage: GraphHoverLineage::default(),
            mark_agent_commits: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BranchIntegrationDefault {
    #[default]
    FastForwardOrMerge,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct BranchIntegrationSettings {
    pub default_operation: BranchIntegrationDefault,
    pub show_choice_menu: bool,
}

impl Default for BranchIntegrationSettings {
    fn default() -> Self {
        Self {
            default_operation: BranchIntegrationDefault::FastForwardOrMerge,
            show_choice_menu: true,
        }
    }
}

pub const MIN_GRAPH_PAGE_SIZE: u32 = 100;
pub const MAX_GRAPH_PAGE_SIZE: u32 = 5_000;
pub const DEFAULT_GRAPH_PAGE_SIZE: u32 = 5_000;
pub const MIN_GRAPH_NODE_LIMIT: u32 = 10_000;
pub const MAX_GRAPH_NODE_LIMIT: u32 = 200_000;
pub const DEFAULT_GRAPH_NODE_LIMIT: u32 = 200_000;
pub const MIN_REFRESH_INTERVAL_MS: u32 = 5_000;
pub const MAX_REFRESH_INTERVAL_MS: u32 = 120_000;
pub const DEFAULT_REFRESH_INTERVAL_MS: u32 = 15_000;
pub const MIN_RECONCILIATION_INTERVAL_MS: u32 = 15_000;
pub const MAX_RECONCILIATION_INTERVAL_MS: u32 = 300_000;
pub const DEFAULT_RECONCILIATION_INTERVAL_MS: u32 = 60_000;
pub const MIN_OFFLINE_QUOTA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_OFFLINE_QUOTA_BYTES: u64 = 64 * 1024 * 1024 * 1024;
pub const DEFAULT_OFFLINE_QUOTA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const INVALID_PERFORMANCE: &str = "performance setting is outside its allowed range";
const INVALID_KEYBOARD_BINDING: &str = "invalid keyboard shortcut binding";
const MIN_FUNCTION_KEY: u8 = 1;
const MAX_FUNCTION_KEY: u8 = 12;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PerformanceSettings {
    pub graph_page_size: u32,
    pub graph_node_limit: u32,
    pub refresh_interval_ms: u32,
    pub reconciliation_interval_ms: u32,
    pub offline_quota_bytes: u64,
    pub show_engine_metrics: bool,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            graph_page_size: DEFAULT_GRAPH_PAGE_SIZE,
            graph_node_limit: DEFAULT_GRAPH_NODE_LIMIT,
            refresh_interval_ms: DEFAULT_REFRESH_INTERVAL_MS,
            reconciliation_interval_ms: DEFAULT_RECONCILIATION_INTERVAL_MS,
            offline_quota_bytes: DEFAULT_OFFLINE_QUOTA_BYTES,
            show_engine_metrics: false,
        }
    }
}

impl PerformanceSettings {
    pub fn validate(&self) -> shared_errors::Result<()> {
        if !(MIN_GRAPH_PAGE_SIZE..=MAX_GRAPH_PAGE_SIZE).contains(&self.graph_page_size)
            || !(MIN_GRAPH_NODE_LIMIT..=MAX_GRAPH_NODE_LIMIT).contains(&self.graph_node_limit)
            || !(MIN_REFRESH_INTERVAL_MS..=MAX_REFRESH_INTERVAL_MS)
                .contains(&self.refresh_interval_ms)
            || !(MIN_RECONCILIATION_INTERVAL_MS..=MAX_RECONCILIATION_INTERVAL_MS)
                .contains(&self.reconciliation_interval_ms)
            || !(MIN_OFFLINE_QUOTA_BYTES..=MAX_OFFLINE_QUOTA_BYTES)
                .contains(&self.offline_quota_bytes)
        {
            return Err(shared_errors::Error::Validation {
                reason: INVALID_PERFORMANCE.to_owned(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct KeyboardSettings {
    pub bindings: std::collections::BTreeMap<String, String>,
}

const EXCLUSIVE_SHORTCUT_PAIRS: &[(&str, &str)] =
    &[(crate::shortcut_ids::COMMIT_STAGED_ID, crate::shortcut_ids::CONFIRM_DIALOG_ID)];

pub fn shortcuts_exclusive(first: &str, second: &str) -> bool {
    EXCLUSIVE_SHORTCUT_PAIRS
        .iter()
        .any(|(a, b)| (*a == first && *b == second) || (*a == second && *b == first))
}

pub const SYNTAX_COLOR_PREFIX: char = '#';
pub const SYNTAX_COLOR_KEY_SEPARATOR: char = '.';
pub const SYNTAX_COLOR_KINDS: [&str; 13] = [
    "keyword",
    "string",
    "number",
    "comment",
    "type",
    "interface",
    "function",
    "macro",
    "property",
    "attribute",
    "tag",
    "constant",
    "label",
];
const SYNTAX_LANGUAGE_ID_MAX_LEN: usize = 32;
const SYNTAX_COLOR_MAX_ENTRIES: usize = 512;
const SYNTAX_COLOR_DIGITS: usize = 6;
const HEX_RADIX: u32 = 16;

pub fn parse_syntax_color(text: &str) -> Option<u32> {
    let digits = text.strip_prefix(SYNTAX_COLOR_PREFIX)?;
    (digits.len() == SYNTAX_COLOR_DIGITS && digits.chars().all(|digit| digit.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, HEX_RADIX).ok())
        .flatten()
}

pub fn check_syntax_colors(
    colors: &std::collections::BTreeMap<String, String>,
) -> std::result::Result<(), shared_errors::SettingsEditRejection> {
    (colors.len() <= SYNTAX_COLOR_MAX_ENTRIES
        && colors
            .iter()
            .all(|(key, color)| syntax_color_key_valid(key) && parse_syntax_color(color).is_some()))
    .then_some(())
    .ok_or(shared_errors::SettingsEditRejection::ValueKindMismatch)
}

fn syntax_color_key_valid(key: &str) -> bool {
    key.split_once(SYNTAX_COLOR_KEY_SEPARATOR).is_some_and(|(language, kind)| {
        (1..=SYNTAX_LANGUAGE_ID_MAX_LEN).contains(&language.len())
            && language.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && SYNTAX_COLOR_KINDS.contains(&kind)
    })
}

pub fn check_keyboard_bindings(
    bindings: &std::collections::BTreeMap<String, String>,
) -> std::result::Result<(), shared_errors::SettingsEditRejection> {
    use shared_errors::SettingsEditRejection as Rejection;
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for (id, chord) in bindings {
        if !crate::shortcut_ids::SHORTCUT_IDS.contains(&id.as_str())
            && !crate::shortcut_ids::RETIRED_SHORTCUT_IDS.contains(&id.as_str())
        {
            return Err(Rejection::UnknownShortcut);
        }
        if chord == KEYBOARD_UNBOUND {
            continue;
        }
        if KeyboardChord::parse(chord).is_none() {
            return Err(Rejection::ChordInvalid);
        }
        if reserved_keyboard_chord(chord) {
            return Err(Rejection::ChordReserved);
        }
        if seen.iter().any(|(seen_id, seen_chord)| {
            *seen_chord == chord.as_str() && !shortcuts_exclusive(seen_id, id)
        }) {
            return Err(Rejection::ChordConflict);
        }
        seen.push((id.as_str(), chord.as_str()));
    }
    Ok(())
}

impl KeyboardSettings {
    pub fn validate(&self) -> shared_errors::Result<()> {
        check_keyboard_bindings(&self.bindings).map_err(|_| shared_errors::Error::Validation {
            reason: INVALID_KEYBOARD_BINDING.to_owned(),
        })
    }
}

fn reserved_keyboard_chord(chord: &str) -> bool {
    if cfg!(target_os = "macos") {
        matches!(chord, "Mod+KeyQ" | "Mod+KeyH" | "Mod+KeyM")
    } else {
        matches!(chord, "Alt+F4" | "Mod+Alt+Delete")
    }
}

pub const KEYBOARD_UNBOUND: &str = "";
const KEYBOARD_CHORD_SEPARATOR: char = '+';
const KEYBOARD_MODIFIER_PRIMARY: &str = "Mod";
const KEYBOARD_MODIFIER_ALT: &str = "Alt";
const KEYBOARD_MODIFIER_SHIFT: &str = "Shift";
const KEYBOARD_LETTER_PREFIX: &str = "Key";
const KEYBOARD_DIGIT_PREFIX: &str = "Digit";
const KEYBOARD_FUNCTION_PREFIX: char = 'F';
const NAMED_KEYBOARD_KEYS: &[(&str, &str)] = &[
    ("ArrowUp", "up"),
    ("ArrowDown", "down"),
    ("ArrowLeft", "left"),
    ("ArrowRight", "right"),
    ("Enter", "enter"),
    ("Escape", "escape"),
    ("Tab", "tab"),
    ("Space", "space"),
    ("Backspace", "backspace"),
    ("Delete", "delete"),
    ("Comma", ","),
    ("Slash", "/"),
    ("Equal", "="),
    ("Minus", "-"),
    ("BracketLeft", "["),
    ("BracketRight", "]"),
    ("BraceLeft", "{"),
    ("BraceRight", "}"),
    ("Add", "+"),
    ("Subtract", "-"),
];

fn single_ascii(text: &str, accepts: fn(&char) -> bool) -> Option<char> {
    let mut characters = text.chars();
    let first = characters.next()?;
    (characters.next().is_none() && accepts(&first)).then_some(first)
}

fn keyboard_key_name(code: &str) -> Option<String> {
    if let Some((_, name)) = NAMED_KEYBOARD_KEYS.iter().find(|(named, _)| *named == code) {
        return Some((*name).to_owned());
    }
    if let Some(letter) = code.strip_prefix(KEYBOARD_LETTER_PREFIX) {
        return single_ascii(letter, char::is_ascii_uppercase)
            .map(|letter| letter.to_ascii_lowercase().to_string());
    }
    if let Some(digit) = code.strip_prefix(KEYBOARD_DIGIT_PREFIX) {
        return single_ascii(digit, char::is_ascii_digit).map(|digit| digit.to_string());
    }
    let number = code.strip_prefix(KEYBOARD_FUNCTION_PREFIX)?;
    let in_range = number.bytes().all(|byte| byte.is_ascii_digit())
        && number
            .parse::<u8>()
            .is_ok_and(|value| (MIN_FUNCTION_KEY..=MAX_FUNCTION_KEY).contains(&value));
    in_range.then(|| code.to_ascii_lowercase())
}

fn keyboard_key_code(name: &str) -> Option<String> {
    if let Some((code, _)) = NAMED_KEYBOARD_KEYS.iter().find(|(_, named)| *named == name) {
        return Some((*code).to_owned());
    }
    let code = match single_ascii(name, |_| true) {
        Some(letter) if letter.is_ascii_lowercase() => {
            format!("{KEYBOARD_LETTER_PREFIX}{}", letter.to_ascii_uppercase())
        }
        Some(digit) if digit.is_ascii_digit() => format!("{KEYBOARD_DIGIT_PREFIX}{digit}"),
        _ => name.to_ascii_uppercase(),
    };
    keyboard_key_name(&code).filter(|resolved| resolved == name).map(|_| code)
}

const KEYBOARD_MODIFIERS: [&str; 3] =
    [KEYBOARD_MODIFIER_PRIMARY, KEYBOARD_MODIFIER_ALT, KEYBOARD_MODIFIER_SHIFT];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardChord {
    pub primary: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl KeyboardChord {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(KEYBOARD_CHORD_SEPARATOR).collect::<Vec<_>>();
        let key = keyboard_key_name(parts.pop()?)?;
        let mut previous = None;
        for part in &parts {
            let rank = KEYBOARD_MODIFIERS.iter().position(|modifier| modifier == part)?;
            if previous >= Some(rank) {
                return None;
            }
            previous = Some(rank);
        }
        Some(Self {
            primary: parts.contains(&KEYBOARD_MODIFIER_PRIMARY),
            alt: parts.contains(&KEYBOARD_MODIFIER_ALT),
            shift: parts.contains(&KEYBOARD_MODIFIER_SHIFT),
            key,
        })
    }

    pub fn text(&self) -> Option<String> {
        let code = keyboard_key_code(&self.key)?;
        let modifiers = [self.primary, self.alt, self.shift]
            .into_iter()
            .zip(KEYBOARD_MODIFIERS)
            .filter_map(|(held, modifier)| held.then_some(modifier));
        Some(
            modifiers
                .chain([code.as_str()])
                .collect::<Vec<_>>()
                .join(&KEYBOARD_CHORD_SEPARATOR.to_string()),
        )
    }
}

pub const MIN_CONCURRENT_AGENTS: u32 = 1;
pub const MAX_CONCURRENT_AGENTS: u32 = 16;
pub const DEFAULT_CONCURRENT_AGENTS: u32 = 4;
pub const MIN_AGENT_VCPUS: u8 = 1;
pub const MAX_AGENT_VCPUS: u8 = 8;
pub const DEFAULT_AGENT_VCPUS: u8 = 2;
pub const MIN_AGENT_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_AGENT_MEMORY_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const DEFAULT_AGENT_MEMORY_BYTES: u64 = 1024 * 1024 * 1024;
pub const MIN_AGENT_RUNTIME_SECONDS: u64 = 1;
pub const MAX_AGENT_RUNTIME_SECONDS: u64 = 24 * 60 * 60;
pub const DEFAULT_AGENT_RUNTIME_SECONDS: u64 = 3600;
pub const MIN_AGENT_OUTPUT_BYTES: u64 = 1;
pub const MAX_AGENT_OUTPUT_BYTES: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_AGENT_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentCli {
    #[default]
    Codex,
    ClaudeCode,
    Antigravity,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AgentsSettings {
    pub reviewer_cli: AgentCli,
    pub feature_cli: AgentCli,
    pub conflict_cli: AgentCli,
    pub codex_model: Option<crate::agent_tooling::ModelField>,
    pub claude_code_model: Option<crate::agent_tooling::ModelField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antigravity_model: Option<crate::agent_tooling::ModelField>,
    pub max_concurrent_agents: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub continue_with_other_account_at_limit: bool,
}

impl Default for AgentsSettings {
    fn default() -> Self {
        Self {
            reviewer_cli: AgentCli::Codex,
            feature_cli: AgentCli::Codex,
            conflict_cli: AgentCli::Codex,
            codex_model: None,
            claude_code_model: None,
            antigravity_model: None,
            max_concurrent_agents: DEFAULT_CONCURRENT_AGENTS,
            continue_with_other_account_at_limit: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentNetworkPolicy {
    Off,
    #[default]
    Allowlist,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SandboxingSettings {
    pub network_policy: AgentNetworkPolicy,
    pub cpu_count: u8,
    pub memory_bytes: u64,
    pub runtime_seconds: u64,
    pub output_bytes: u64,
    pub microvm_scratch_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettingsStatus {
    pub codex_installed: Option<bool>,
    pub claude_code_installed: Option<bool>,
    #[serde(default)]
    pub antigravity_installed: Option<bool>,
    pub effective_backend: Option<crate::agent_runtime::IsolationClass>,
    pub fallback_reason: Option<shared_errors::MicroVmRefusal>,
    pub mcp_endpoint_enabled: bool,
    pub mcp_endpoint_address: Option<String>,
}

impl Default for SandboxingSettings {
    fn default() -> Self {
        Self {
            network_policy: AgentNetworkPolicy::Allowlist,
            cpu_count: DEFAULT_AGENT_VCPUS,
            memory_bytes: DEFAULT_AGENT_MEMORY_BYTES,
            runtime_seconds: DEFAULT_AGENT_RUNTIME_SECONDS,
            output_bytes: DEFAULT_AGENT_OUTPUT_BYTES,
            microvm_scratch_root: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct WorktreeSettings {
    pub default_parent_template: String,
    pub branch_prefix: String,
    pub prune_stale_on_open: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct FeedbackSettings {
    pub last_email: String,
    pub identified: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PointerSharing {
    #[default]
    Ask,
    On,
    Off,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PresenceSettings {
    pub show_pointer: PointerSharing,
    pub relay: TeamRelay,
    #[serde(deserialize_with = "deserialize_relay_url")]
    pub relay_url: String,
    pub share_weekly_totals: bool,
}

fn deserialize_relay_url<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    <String as serde::Deserialize>::deserialize(deserializer).map(ascii_relay_url)
}

pub fn ascii_relay_url(raw: String) -> String {
    match url::Url::parse(&raw) {
        Ok(url) if !raw.is_ascii() => url.into(),
        _ => raw,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TeamRelay {
    #[default]
    Account,
    Own,
    Off,
}

pub const MAX_TEAM_RELAY_URL_BYTES: usize = 2048;
const SECURE_SCHEME: &str = "https";
const PLAIN_SCHEME: &str = "http";
const LOOPBACK_HOST_NAME: &str = "localhost";
const ROOT_PATH: &str = "/";
const INVALID_TEAM_RELAY_URL: &str =
    "relay address must be an https URL without user name, path or query";

pub fn team_relay_url_valid(raw: &str) -> bool {
    if raw.len() > MAX_TEAM_RELAY_URL_BYTES {
        return false;
    }
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    let loopback = match url.host() {
        Some(url::Host::Domain(name)) => name == LOOPBACK_HOST_NAME,
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => return false,
    };
    (url.scheme() == SECURE_SCHEME || url.scheme() == PLAIN_SCHEME && loopback)
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == ROOT_PATH
        && url.query().is_none()
        && url.fragment().is_none()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AppSettings {
    pub automatic_fetch: crate::automatic_fetch::AutomaticFetchSettings,
    pub general: GeneralSettings,
    pub appearance: AppearanceSettings,
    pub diff_layout: DiffLayout,
    pub diff_scope: DiffScope,
    pub after_review_submit: AfterReviewSubmit,
    pub review_order: crate::review_order::ReviewOrderRules,
    pub dependency_insights: crate::dependency_insights::DependencyInsightSettings,
    pub branch_integration: BranchIntegrationSettings,
    #[serde(default)]
    pub performance: PerformanceSettings,
    #[serde(default)]
    pub keyboard: KeyboardSettings,
    #[serde(default)]
    pub agents: AgentsSettings,
    #[serde(default)]
    pub sandboxing: SandboxingSettings,
    #[serde(default)]
    pub worktrees: WorktreeSettings,
    #[serde(default)]
    pub feedback: FeedbackSettings,
    #[serde(default)]
    pub presence: PresenceSettings,
    #[serde(default)]
    pub notifications: crate::notifications::NotificationSettings,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub setup_offered: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub antigravity_terms_confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone_folder: Option<String>,
    #[serde(default, skip_serializing_if = "crate::app_update::VersionCheckSettings::is_default")]
    pub version_check: crate::app_update::VersionCheckSettings,
}

pub const MAX_SCRATCH_ROOT_PATH_BYTES: usize = 4096;

pub fn scratch_root_shape_valid(raw: &str) -> bool {
    let path = std::path::Path::new(raw);
    !raw.is_empty()
        && raw.len() <= MAX_SCRATCH_ROOT_PATH_BYTES
        && path.is_absolute()
        && path.components().all(|component| {
            matches!(component, std::path::Component::RootDir | std::path::Component::Normal(_))
        })
}

const INVALID_SCRATCH_ROOT: &str = "the working folder for virtual machines must be a full path";
const INVALID_AGENT_LIMITS: &str = "agent settings exceed runtime limits";
const ANTIGRAVITY_NEEDS_CHOICE: &str = "Antigravity runs only where you choose it for a run";
const INVALID_WORKTREE_SETTINGS: &str = "invalid worktree settings";
const WORKTREE_PARENT_PLACEHOLDERS: [&str; 2] = ["{repo}", "{branch}"];

fn invalid(reason: String) -> shared_errors::Error {
    shared_errors::Error::Validation { reason }
}

impl AppearanceSettings {
    fn validate(&self) -> shared_errors::Result<()> {
        let scale = self.scale_percent;
        if !(MIN_INTERFACE_SCALE_PERCENT..=MAX_INTERFACE_SCALE_PERCENT).contains(&scale)
            || !(scale - MIN_INTERFACE_SCALE_PERCENT).is_multiple_of(INTERFACE_SCALE_STEP_PERCENT)
        {
            return Err(invalid(format!(
                "interface scale must be between {MIN_INTERFACE_SCALE_PERCENT} and {MAX_INTERFACE_SCALE_PERCENT} percent in steps of {INTERFACE_SCALE_STEP_PERCENT}"
            )));
        }
        if !(MIN_UI_FONT_SIZE_PX..=MAX_UI_FONT_SIZE_PX).contains(&self.font_size_px) {
            return Err(invalid(format!(
                "UI font size must be between {MIN_UI_FONT_SIZE_PX} and {MAX_UI_FONT_SIZE_PX} px"
            )));
        }
        Ok(())
    }
}

impl WorktreeSettings {
    fn validate(&self) -> shared_errors::Result<()> {
        let template = &self.default_parent_template;
        let unplaced = WORKTREE_PARENT_PLACEHOLDERS
            .iter()
            .fold(template.clone(), |text, placeholder| text.replace(placeholder, ""));
        if template.chars().any(char::is_control)
            || !template.is_empty() && !std::path::Path::new(template).is_absolute()
            || template.contains('{') && unplaced.contains(['{', '}'])
            || self.branch_prefix.chars().any(char::is_control)
            || self.branch_prefix.starts_with('/')
            || self.branch_prefix.contains("..")
        {
            return Err(invalid(INVALID_WORKTREE_SETTINGS.to_owned()));
        }
        Ok(())
    }
}

impl AppSettings {
    pub fn validated(&self) -> shared_errors::Result<&Self> {
        self.appearance.validate()?;
        self.performance.validate()?;
        self.keyboard.validate()?;
        self.worktrees.validate()?;
        self.notifications.validated()?;
        if !self.presence.relay_url.is_empty() && !team_relay_url_valid(&self.presence.relay_url) {
            return Err(invalid(INVALID_TEAM_RELAY_URL.to_owned()));
        }
        if !(MIN_CONCURRENT_AGENTS..=MAX_CONCURRENT_AGENTS)
            .contains(&self.agents.max_concurrent_agents)
            || !(MIN_AGENT_VCPUS..=MAX_AGENT_VCPUS).contains(&self.sandboxing.cpu_count)
            || !(MIN_AGENT_MEMORY_BYTES..=MAX_AGENT_MEMORY_BYTES)
                .contains(&self.sandboxing.memory_bytes)
            || !(MIN_AGENT_RUNTIME_SECONDS..=MAX_AGENT_RUNTIME_SECONDS)
                .contains(&self.sandboxing.runtime_seconds)
            || !(MIN_AGENT_OUTPUT_BYTES..=MAX_AGENT_OUTPUT_BYTES)
                .contains(&self.sandboxing.output_bytes)
        {
            return Err(invalid(INVALID_AGENT_LIMITS.to_owned()));
        }
        if [self.agents.reviewer_cli, self.agents.feature_cli, self.agents.conflict_cli]
            .contains(&AgentCli::Antigravity)
        {
            return Err(invalid(ANTIGRAVITY_NEEDS_CHOICE.to_owned()));
        }
        if self
            .sandboxing
            .microvm_scratch_root
            .as_deref()
            .is_some_and(|root| !root.trim().is_empty() && !scratch_root_shape_valid(root))
        {
            return Err(invalid(INVALID_SCRATCH_ROOT.to_owned()));
        }
        self.review_order.validated()?;
        self.dependency_insights.validated()?;
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreIdentity {
    pub file_name: String,
    pub schema_version: u32,
    pub commit_graph_cache_rows: u64,
    pub worktree_view_state_rows: u64,
    pub app_settings_rows: u64,
    pub workspace_session_rows: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTab {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub repository_path: Option<String>,
    pub surface: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<WorkspaceReview>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkspaceSession {
    pub tabs: Vec<WorkspaceTab>,
    pub active_tab_id: Option<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub palette_uses: std::collections::BTreeMap<String, u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceReview {
    pub connection_id: String,
    pub remote_id: String,
    pub full_path: String,
    pub number: u64,
}
