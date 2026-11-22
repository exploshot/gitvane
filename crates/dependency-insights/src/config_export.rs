use chrono::NaiveDate;
use serde::Serialize;
use shared_errors::{Error, Result};
use shared_types::{DependencyPolicy, DependencyPolicyState, Ecosystem, PolicyKind};

use crate::policy::is_active;

const CARGO_CONFIG_PATH: &str = ".cargo/config.toml";
const PNPM_CONFIG_PATH: &str = "pnpm-workspace.yaml";
const NPMRC_PATH: &str = ".npmrc";
const YARN_CONFIG_PATH: &str = ".yarnrc.yml";
const DEPENDABOT_PATH: &str = ".github/dependabot.yml";
const OSV_CONFIG_PATH: &str = "osv-scanner.toml";
const DENY_CONFIG_PATH: &str = "deny.toml";
const MINUTES_PER_DAY: u32 = 1_440;
const DEPENDABOT_VERSION: u8 = 2;
const DEPENDABOT_DIRECTORY: &str = "/";
const DEPENDABOT_INTERVAL: &str = "daily";
const DEPENDABOT_MIN_MAJOR_DAYS: u32 = 14;
const DEPENDABOT_MAJOR_UPDATE: &str = "version-update:semver-major";
const UNIX_EPOCH_DAYS_FROM_CE: i64 = 719_163;
const INVALID_EXPIRY: &str = "advisory waiver expiry is not a calendar date";
const COOLDOWN_OVERFLOW: &str = "cooldown days overflow the release age in minutes";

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSection {
    pub tool: ConfigTool,
    pub files: Vec<ConfigFile>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PnpmConfig {
    minimum_release_age: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct YarnConfig {
    npm_minimal_age_gate: String,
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

#[derive(Serialize)]
struct OsvConfig {
    #[serde(rename = "IgnoredVulns")]
    ignored: Vec<OsvIgnore>,
}

#[derive(Serialize)]
struct OsvIgnore {
    id: String,
    #[serde(rename = "ignoreUntil")]
    ignore_until: toml::value::Datetime,
    reason: String,
}

#[derive(Serialize)]
struct DenyConfig {
    advisories: DenyAdvisories,
}

#[derive(Serialize)]
struct DenyAdvisories {
    ignore: Vec<String>,
}

fn serialization(reason: impl ToString) -> Error {
    Error::Validation { reason: reason.to_string() }
}

fn file(path: &str, content: String) -> ConfigFile {
    ConfigFile { path: path.to_owned(), content }
}

fn yaml(path: &str, value: &impl Serialize) -> Result<ConfigFile> {
    Ok(file(path, serde_yaml::to_string(value).map_err(serialization)?))
}

fn expiry(day: i64) -> Result<toml::value::Datetime> {
    i32::try_from(day + UNIX_EPOCH_DAYS_FROM_CE)
        .ok()
        .and_then(NaiveDate::from_num_days_from_ce_opt)
        .and_then(|date| date.to_string().parse().ok())
        .ok_or_else(|| serialization(INVALID_EXPIRY))
}

fn ecosystem_key(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::Npm => "npm",
        Ecosystem::CratesIo => "cargo",
    }
}

fn ignore_entry(policy: &DependencyPolicy) -> Option<DependabotIgnore> {
    let (versions, update_types) = match policy.kind {
        PolicyKind::Skip => (Some(vec![policy.version.clone()]), None),
        PolicyKind::Stay => (None, Some(vec![DEPENDABOT_MAJOR_UPDATE])),
        PolicyKind::Defer | PolicyKind::Waiver => return None,
    };
    Some(DependabotIgnore { name: policy.package.clone(), versions, update_types })
}

fn dependabot(state: &DependencyPolicyState, today: i64) -> Result<ConfigFile> {
    let updates = [Ecosystem::CratesIo, Ecosystem::Npm]
        .into_iter()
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
    yaml(DEPENDABOT_PATH, &Dependabot { version: DEPENDABOT_VERSION, updates })
}

fn waivers(state: &DependencyPolicyState, today: i64) -> Result<Vec<ConfigFile>> {
    let active: Vec<(&DependencyPolicy, &String, i64)> = state
        .policies
        .iter()
        .filter(|policy| policy.kind == PolicyKind::Waiver && is_active(policy, today))
        .filter_map(|policy| Some((policy, policy.advisory.as_ref()?, policy.until_day?)))
        .collect();
    if active.is_empty() {
        return Ok(Vec::new());
    }
    let ignored = active
        .iter()
        .map(|&(policy, advisory, until)| {
            Ok(OsvIgnore {
                id: advisory.clone(),
                ignore_until: expiry(until)?,
                reason: policy.reason.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut files = vec![file(
        OSV_CONFIG_PATH,
        toml::to_string(&OsvConfig { ignored }).map_err(serialization)?,
    )];
    let cargo: Vec<String> = active
        .iter()
        .filter(|(policy, ..)| policy.ecosystem == Ecosystem::CratesIo)
        .map(|(_, advisory, _)| (*advisory).clone())
        .collect();
    if !cargo.is_empty() {
        let deny = DenyConfig { advisories: DenyAdvisories { ignore: cargo } };
        files.push(file(DENY_CONFIG_PATH, toml::to_string(&deny).map_err(serialization)?));
    }
    Ok(files)
}

pub fn export(state: &DependencyPolicyState, today: i64) -> Result<Vec<ConfigSection>> {
    let cargo_days = state.cooldown.days_for(Ecosystem::CratesIo);
    let npm_days = state.cooldown.days_for(Ecosystem::Npm);
    let minutes =
        npm_days.checked_mul(MINUTES_PER_DAY).ok_or_else(|| serialization(COOLDOWN_OVERFLOW))?;
    let sections = [
        (
            ConfigTool::Cargo,
            vec![file(
                CARGO_CONFIG_PATH,
                format!("[registry]\nglobal-min-publish-age = \"{cargo_days} days\"\n"),
            )],
        ),
        (
            ConfigTool::Pnpm,
            vec![yaml(PNPM_CONFIG_PATH, &PnpmConfig { minimum_release_age: minutes })?],
        ),
        (ConfigTool::Npm, vec![file(NPMRC_PATH, format!("min-release-age={npm_days}\n"))]),
        (
            ConfigTool::Yarn,
            vec![yaml(
                YARN_CONFIG_PATH,
                &YarnConfig { npm_minimal_age_gate: format!("{npm_days}d") },
            )?],
        ),
        (ConfigTool::Dependabot, vec![dependabot(state, today)?]),
        (ConfigTool::Waivers, waivers(state, today)?),
    ];
    Ok(sections.into_iter().map(|(tool, files)| ConfigSection { tool, files }).collect())
}
