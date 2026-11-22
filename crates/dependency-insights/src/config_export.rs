use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::Serialize;
use shared_errors::{Error, Result};
use shared_types::{DependencyPolicy, DependencyPolicyState, Ecosystem, PolicyKind};
use toml_edit::{
    Array, ArrayOfTables, Datetime, DocumentMut, InlineTable, Item, Table, Value, table, value,
};

use crate::policy::is_active;

const CARGO_CONFIG_PATH: &str = ".cargo/config.toml";
const PNPM_CONFIG_PATH: &str = "pnpm-workspace.yaml";
const NPMRC_PATH: &str = ".npmrc";
const YARN_CONFIG_PATH: &str = ".yarnrc.yml";
const DEPENDABOT_PATH: &str = ".github/dependabot.yml";
const OSV_CONFIG_PATH: &str = "osv-scanner.toml";
const DENY_CONFIG_PATH: &str = "deny.toml";
pub const CONFIG_PATHS: [&str; 7] = [
    CARGO_CONFIG_PATH,
    PNPM_CONFIG_PATH,
    NPMRC_PATH,
    YARN_CONFIG_PATH,
    DEPENDABOT_PATH,
    OSV_CONFIG_PATH,
    DENY_CONFIG_PATH,
];
const MINUTES_PER_DAY: u32 = 1_440;
const DEPENDABOT_VERSION: u8 = 2;
const DEPENDABOT_DIRECTORY: &str = "/";
const DEPENDABOT_INTERVAL: &str = "daily";
const DEPENDABOT_MIN_MAJOR_DAYS: u32 = 14;
const DEPENDABOT_MAJOR_UPDATE: &str = "version-update:semver-major";
const UNIX_EPOCH_DAYS_FROM_CE: i64 = 719_163;
const INVALID_EXPIRY: &str = "advisory waiver expiry is not a calendar date";
const COOLDOWN_OVERFLOW: &str = "cooldown days overflow the release age in minutes";
const PNPM_KEY: &str = "minimumReleaseAge";
const NPMRC_KEY: &str = "min-release-age";
const YARN_KEY: &str = "npmMinimalAgeGate";
const EXPIRY_MARKER: &str = "(until ";
const YAML_SEPARATOR: char = ':';
const NPMRC_SEPARATOR: char = '=';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigTool {
    Cargo,
    Pnpm,
    Npm,
    Yarn,
    Dependabot,
    Waivers,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFile {
    pub path: String,
    pub content: String,
    pub preimage: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSection {
    pub tool: ConfigTool,
    pub files: Vec<ConfigFile>,
    pub unavailable: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ExportContext {
    pub ecosystems: Vec<Ecosystem>,
    pub existing: BTreeMap<String, String>,
}

impl ExportContext {
    fn has(&self, ecosystem: Ecosystem) -> bool {
        self.ecosystems.contains(&ecosystem)
    }

    fn file(&self, path: &str, content: String) -> ConfigFile {
        ConfigFile { path: path.to_owned(), content, preimage: self.existing.get(path).cloned() }
    }

    fn toml(&self, path: &str) -> Result<DocumentMut> {
        match self.existing.get(path) {
            Some(text) => text.parse().map_err(|_| unmergeable(path)),
            None => Ok(DocumentMut::new()),
        }
    }
}

#[derive(Serialize)]
struct Dependabot {
    version: u8,
    updates: Vec<DependabotUpdate>,
}

#[derive(Serialize)]
struct DependabotUpdate {
    #[serde(rename = "package-ecosystem")]
    ecosystem: &'static str,
    directory: &'static str,
    schedule: DependabotSchedule,
    cooldown: DependabotCooldown,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ignore: Vec<DependabotIgnore>,
}

#[derive(Serialize)]
struct DependabotSchedule {
    interval: &'static str,
}

#[derive(Serialize)]
struct DependabotCooldown {
    #[serde(rename = "default-days")]
    default_days: u32,
    #[serde(rename = "semver-major-days")]
    semver_major_days: u32,
}

#[derive(Serialize)]
struct DependabotIgnore {
    #[serde(rename = "dependency-name")]
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    versions: Option<Vec<String>>,
    #[serde(rename = "update-types", skip_serializing_if = "Option::is_none")]
    update_types: Option<Vec<&'static str>>,
}

struct Waiver<'a> {
    policy: &'a DependencyPolicy,
    advisory: &'a str,
    until: Datetime,
}

fn invalid(reason: impl ToString) -> Error {
    Error::Validation { reason: reason.to_string() }
}

fn unmergeable(path: &str) -> Error {
    invalid(format!("{path} cannot be merged safely; edit it by hand"))
}

fn expiry(day: i64) -> Result<Datetime> {
    i32::try_from(day + UNIX_EPOCH_DAYS_FROM_CE)
        .ok()
        .and_then(NaiveDate::from_num_days_from_ce_opt)
        .and_then(|date| date.to_string().parse().ok())
        .ok_or_else(|| invalid(INVALID_EXPIRY))
}

fn ecosystem_key(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::Npm => "npm",
        Ecosystem::CratesIo => "cargo",
    }
}

fn upsert_line(
    context: &ExportContext,
    path: &str,
    separator: char,
    key: &str,
    line: String,
) -> Result<ConfigFile> {
    let Some(text) = context.existing.get(path) else {
        return Ok(context.file(path, format!("{line}\n")));
    };
    let mut lines: Vec<&str> = text.lines().collect();
    let position = lines.iter().position(|row| {
        !row.starts_with(char::is_whitespace)
            && row.split_once(separator).is_some_and(|(name, _)| name.trim() == key)
    });
    match position {
        Some(index) => {
            let continued = lines.get(index + 1).is_some_and(|next| {
                next.starts_with(char::is_whitespace) && !next.trim().is_empty()
            });
            if continued {
                return Err(unmergeable(path));
            }
            if let Some(row) = lines.get_mut(index) {
                *row = line.as_str();
            }
        }
        None => lines.push(line.as_str()),
    }
    Ok(context.file(path, format!("{}\n", lines.join("\n"))))
}

fn cargo_config(context: &ExportContext, days: u32) -> Result<ConfigFile> {
    let mut document = context.toml(CARGO_CONFIG_PATH)?;
    document
        .entry("registry")
        .or_insert_with(table)
        .as_table_mut()
        .ok_or_else(|| unmergeable(CARGO_CONFIG_PATH))?
        .insert("global-min-publish-age", value(format!("{days} days")));
    Ok(context.file(CARGO_CONFIG_PATH, document.to_string()))
}

fn ignore_entry(policy: &DependencyPolicy) -> Option<DependabotIgnore> {
    let (versions, update_types) = match policy.kind {
        PolicyKind::Skip => (Some(vec![policy.version.clone()]), None),
        PolicyKind::Stay => (None, Some(vec![DEPENDABOT_MAJOR_UPDATE])),
        PolicyKind::Defer | PolicyKind::Waiver => return None,
    };
    Some(DependabotIgnore { name: policy.package.clone(), versions, update_types })
}

fn dependabot(
    context: &ExportContext,
    state: &DependencyPolicyState,
    today: i64,
) -> Result<ConfigFile> {
    if context.existing.contains_key(DEPENDABOT_PATH) {
        return Err(unmergeable(DEPENDABOT_PATH));
    }
    let updates = [Ecosystem::CratesIo, Ecosystem::Npm]
        .into_iter()
        .filter(|ecosystem| context.has(*ecosystem))
        .map(|ecosystem| {
            let days = state.cooldown.days_for(ecosystem);
            DependabotUpdate {
                ecosystem: ecosystem_key(ecosystem),
                directory: DEPENDABOT_DIRECTORY,
                schedule: DependabotSchedule { interval: DEPENDABOT_INTERVAL },
                cooldown: DependabotCooldown {
                    default_days: days,
                    semver_major_days: days.max(DEPENDABOT_MIN_MAJOR_DAYS),
                },
                ignore: state
                    .policies
                    .iter()
                    .filter(|policy| policy.ecosystem == ecosystem && is_active(policy, today))
                    .filter_map(ignore_entry)
                    .collect(),
            }
        })
        .collect();
    let content = serde_yaml::to_string(&Dependabot { version: DEPENDABOT_VERSION, updates })
        .map_err(invalid)?;
    Ok(context.file(DEPENDABOT_PATH, content))
}

fn osv_config(context: &ExportContext, waivers: &[Waiver<'_>]) -> Result<ConfigFile> {
    let mut document = context.toml(OSV_CONFIG_PATH)?;
    let ignored = document
        .entry("IgnoredVulns")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| unmergeable(OSV_CONFIG_PATH))?;
    for waiver in waivers {
        let existing = ignored
            .iter()
            .position(|entry| entry.get("id").and_then(Item::as_str) == Some(waiver.advisory));
        let index = match existing {
            Some(index) => index,
            None => {
                let mut entry = Table::new();
                entry.insert("id", value(waiver.advisory));
                ignored.push(entry);
                ignored.len() - 1
            }
        };
        let entry = ignored.get_mut(index).ok_or_else(|| unmergeable(OSV_CONFIG_PATH))?;
        entry.insert("ignoreUntil", value(waiver.until));
        entry.insert("reason", value(waiver.policy.reason.as_str()));
    }
    Ok(context.file(OSV_CONFIG_PATH, document.to_string()))
}

fn ignored_id(item: &Value) -> Option<&str> {
    item.as_str().or_else(|| item.as_inline_table()?.get("id")?.as_str())
}

fn exported_entry(item: &Value) -> bool {
    item.as_inline_table()
        .and_then(|entry| entry.get("reason")?.as_str())
        .is_some_and(|reason| reason.ends_with(')') && reason.contains(EXPIRY_MARKER))
}

fn deny_config(context: &ExportContext, waivers: &[Waiver<'_>]) -> Result<ConfigFile> {
    let mut document = context.toml(DENY_CONFIG_PATH)?;
    let ignore = document
        .entry("advisories")
        .or_insert_with(table)
        .as_table_mut()
        .ok_or_else(|| unmergeable(DENY_CONFIG_PATH))?
        .entry("ignore")
        .or_insert_with(|| value(Array::new()))
        .as_array_mut()
        .ok_or_else(|| unmergeable(DENY_CONFIG_PATH))?;
    ignore.retain(|item| !exported_entry(item));
    for waiver in waivers {
        if ignore.iter().any(|item| ignored_id(item) == Some(waiver.advisory)) {
            continue;
        }
        let mut entry = InlineTable::new();
        entry.insert("id", waiver.advisory.into());
        entry.insert(
            "reason",
            format!("{} {EXPIRY_MARKER}{})", waiver.policy.reason, waiver.until).into(),
        );
        ignore.push(Value::InlineTable(entry));
    }
    Ok(context.file(DENY_CONFIG_PATH, document.to_string()))
}

fn active_waivers(state: &DependencyPolicyState, today: i64) -> Result<Vec<Waiver<'_>>> {
    state
        .policies
        .iter()
        .filter(|policy| policy.kind == PolicyKind::Waiver && is_active(policy, today))
        .filter_map(|policy| Some((policy, policy.advisory.as_deref()?, policy.until_day?)))
        .map(|(policy, advisory, until)| Ok(Waiver { policy, advisory, until: expiry(until)? }))
        .collect()
}

fn refuse_scoped(state: &DependencyPolicyState, today: i64) -> Result<()> {
    match state.policies.iter().find(|policy| {
        policy.manifest.is_some() && policy.kind != PolicyKind::Defer && is_active(policy, today)
    }) {
        Some(policy) => Err(invalid(format!(
            "{} is scoped to one manifest and cannot be exported repository-wide",
            policy.package
        ))),
        None => Ok(()),
    }
}

fn section(tool: ConfigTool, files: Result<Vec<ConfigFile>>) -> ConfigSection {
    match files {
        Ok(files) => ConfigSection { tool, files, unavailable: None },
        Err(error) => {
            ConfigSection { tool, files: Vec::new(), unavailable: Some(error.to_string()) }
        }
    }
}

fn waiver_files(
    context: &ExportContext,
    state: &DependencyPolicyState,
    today: i64,
) -> Result<Vec<ConfigFile>> {
    refuse_scoped(state, today)?;
    let active = active_waivers(state, today)?;
    let mut files = Vec::new();
    if !active.is_empty() {
        files.push(osv_config(context, &active)?);
    }
    if context.has(Ecosystem::CratesIo) {
        let cargo: Vec<Waiver<'_>> = active
            .into_iter()
            .filter(|waiver| waiver.policy.ecosystem == Ecosystem::CratesIo)
            .collect();
        let existing = context.existing.get(DENY_CONFIG_PATH);
        let deny = deny_config(context, &cargo)?;
        if !cargo.is_empty() || existing.is_some_and(|text| *text != deny.content) {
            files.push(deny);
        }
    }
    Ok(files)
}

fn export_files(files: Result<ConfigFile>) -> Result<Vec<ConfigFile>> {
    files.map(|file| vec![file])
}

pub fn export(
    state: &DependencyPolicyState,
    context: &ExportContext,
    today: i64,
) -> Vec<ConfigSection> {
    let mut sections = Vec::new();
    if context.has(Ecosystem::CratesIo) {
        let days = state.cooldown.days_for(Ecosystem::CratesIo);
        sections.push(section(ConfigTool::Cargo, export_files(cargo_config(context, days))));
    }
    if context.has(Ecosystem::Npm) {
        let days = state.cooldown.days_for(Ecosystem::Npm);
        let minutes = days.checked_mul(MINUTES_PER_DAY).ok_or_else(|| invalid(COOLDOWN_OVERFLOW));
        let pnpm = minutes.and_then(|minutes| {
            let line = format!("{PNPM_KEY}: {minutes}");
            upsert_line(context, PNPM_CONFIG_PATH, YAML_SEPARATOR, PNPM_KEY, line)
        });
        let npmrc = upsert_line(
            context,
            NPMRC_PATH,
            NPMRC_SEPARATOR,
            NPMRC_KEY,
            format!("{NPMRC_KEY}={days}"),
        );
        let yarn = upsert_line(
            context,
            YARN_CONFIG_PATH,
            YAML_SEPARATOR,
            YARN_KEY,
            format!("{YARN_KEY}: {days}d"),
        );
        sections.push(section(ConfigTool::Pnpm, export_files(pnpm)));
        sections.push(section(ConfigTool::Npm, export_files(npmrc)));
        sections.push(section(ConfigTool::Yarn, export_files(yarn)));
    }
    if !context.ecosystems.is_empty() {
        let dependabot = refuse_scoped(state, today)
            .and_then(|()| dependabot(context, state, today))
            .map(|file| vec![file]);
        sections.push(section(ConfigTool::Dependabot, dependabot));
    }
    let waivers = waiver_files(context, state, today);
    if !matches!(&waivers, Ok(files) if files.is_empty()) {
        sections.push(section(ConfigTool::Waivers, waivers));
    }
    sections
}
