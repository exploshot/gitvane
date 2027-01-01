use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::Path;

use chrono::NaiveDate;
use serde::Serialize;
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
pub(crate) const DENY_CONFIG_PATH: &str = "deny.toml";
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
const PNPM_KEY: &str = "minimumReleaseAge";
const NPMRC_KEY: &str = "min-release-age";
const YARN_KEY: &str = "npmMinimalAgeGate";
const OWNED_REASON_PREFIX: &str = " [gitvane until ";
const OWNED_REASON_SUFFIX: char = ']';
const PNPM_EXCLUDE_KEY: &str = "minimumReleaseAgeExclude";
const YAML_SEPARATOR: char = ':';
const NPMRC_SEPARATOR: char = '=';
const KEY_QUOTES: [char; 2] = ['\'', '"'];
const SECTION_OPEN: char = '[';
const FLOW_OPEN: char = '{';
const YAML_COMMENT_MARK: &str = " #";
const YAML_COMMENT_LINE: char = '#';
const LIST_ITEM_MARK: char = '-';
const LIST_ITEM_PREFIX: &str = "- ";
const DEFAULT_LIST_INDENT: usize = 2;
const OWNED_ITEM_MARK: &str = " # gitvane";
const CRLF: &str = "\r\n";
const LF: &str = "\n";
const TOML_EXTENSION: &str = "toml";
const YAML_EXTENSIONS: [&str; 2] = ["yml", "yaml"];
const UNVERIFIED_CARGO: [ConfigNote; 2] =
    [ConfigNote::NoPerPackageDefer, ConfigNote::UnverifiedSyntax];
const UNVERIFIED: [ConfigNote; 1] = [ConfigNote::UnverifiedSyntax];
const DEPENDABOT_NOTES: [ConfigNote; 1] = [ConfigNote::DeferStaysInStore];
const DENY_NOTES: [ConfigNote; 1] = [ConfigNote::ExpiryHeldByGitVane];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Unavailable {
    Unreadable { cause: String },
    Unmergeable,
    Scoped { package: String },
    AcceptedRisk,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ConfigNote {
    NoPerPackageDefer,
    DeferStaysInStore,
    ExpiryHeldByGitVane,
    UnverifiedSyntax,
    AcceptedRiskLeftOut,
}

type Section<T> = std::result::Result<T, Unavailable>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ConfigTool {
    Cargo,
    Pnpm,
    Npm,
    Yarn,
    Dependabot,
    Waivers,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigFile {
    pub path: String,
    pub content: String,
    pub preimage: Option<String>,
    pub notes: Vec<ConfigNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigSection {
    pub tool: ConfigTool,
    pub files: Vec<ConfigFile>,
    pub unavailable: Option<Unavailable>,
}

#[derive(Debug, Clone, Default)]
pub struct ExportContext {
    pub ecosystems: Vec<Ecosystem>,
    pub existing: BTreeMap<String, String>,
    pub unreadable: BTreeMap<String, String>,
    pub advisory_packages: BTreeSet<String>,
}

fn verified(path: &str, content: &str) -> Section<()> {
    match Path::new(path).extension().and_then(OsStr::to_str) {
        Some(TOML_EXTENSION) => {
            content.parse::<DocumentMut>().map(drop).map_err(|_| Unavailable::Invalid)
        }
        Some(extension) if YAML_EXTENSIONS.contains(&extension) => {
            serde_yaml::from_str::<serde_yaml::Value>(content)
                .map(drop)
                .map_err(|_| Unavailable::Invalid)
        }
        _ => Ok(()),
    }
}

impl ExportContext {
    fn has(&self, ecosystem: Ecosystem) -> bool {
        self.ecosystems.contains(&ecosystem)
    }

    fn file(&self, path: &str, content: String, notes: &[ConfigNote]) -> Section<ConfigFile> {
        verified(path, &content)?;
        Ok(ConfigFile {
            path: path.to_owned(),
            content,
            preimage: self.existing.get(path).cloned(),
            notes: notes.to_vec(),
        })
    }

    fn readable(&self, path: &str) -> Section<()> {
        self.unreadable
            .get(path)
            .map_or(Ok(()), |cause| Err(Unavailable::Unreadable { cause: cause.clone() }))
    }

    fn text(&self, path: &str) -> &str {
        self.existing.get(path).map_or("", String::as_str)
    }

    fn toml(&self, path: &str) -> Section<DocumentMut> {
        self.readable(path)?;
        self.text(path).parse().map_err(|_| Unavailable::Unmergeable)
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

fn expiry(day: i64) -> Section<Datetime> {
    i32::try_from(day + UNIX_EPOCH_DAYS_FROM_CE)
        .ok()
        .and_then(NaiveDate::from_num_days_from_ce_opt)
        .and_then(|date| date.to_string().parse().ok())
        .ok_or(Unavailable::Invalid)
}

fn ecosystem_key(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::Npm => "npm",
        Ecosystem::CratesIo => "cargo",
        Ecosystem::NuGet => "nuget",
        Ecosystem::PyPi => "pypi",
        Ecosystem::Go => "go",
        Ecosystem::Maven => "maven",
        Ecosystem::Conan => "conan",
        Ecosystem::Vcpkg => "vcpkg",
        Ecosystem::Other => "other",
    }
}

fn top_level(row: &str, separator: char, key: &str) -> bool {
    !row.starts_with(char::is_whitespace)
        && row
            .split_once(separator)
            .is_some_and(|(name, _)| name.trim().trim_matches(KEY_QUOTES) == key)
}

fn continues(row: &str, list: bool) -> bool {
    (row.starts_with(char::is_whitespace) && !row.trim().is_empty())
        || (list && row.starts_with(LIST_ITEM_MARK))
}

fn skippable(row: &str) -> bool {
    let row = row.trim();
    row.is_empty() || row.starts_with(YAML_COMMENT_LINE)
}

fn trailing_comment(row: &str, separator: char) -> &str {
    if separator == YAML_SEPARATOR {
        row.find(YAML_COMMENT_MARK).map_or("", |at| &row[at..])
    } else {
        ""
    }
}

fn inline_value(row: &str, separator: char) -> bool {
    row.split_once(separator).is_some_and(|(_, value)| {
        let value = value.trim();
        !value.is_empty() && !value.starts_with(YAML_COMMENT_LINE)
    })
}

fn list_indent<'a>(rows: impl Iterator<Item = &'a String>) -> Section<usize> {
    let indents = rows
        .filter(|row| {
            row.trim_start()
                .strip_prefix(LIST_ITEM_MARK)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        })
        .map(|row| row.len() - row.trim_start().len())
        .collect::<BTreeSet<_>>();
    match indents.len() {
        0 => Ok(DEFAULT_LIST_INDENT),
        1 => indents.first().copied().ok_or(Unavailable::Unmergeable),
        _ => Err(Unavailable::Unmergeable),
    }
}

fn merged_list(head: &str, existing: &[String], items: &BTreeSet<String>) -> Section<Vec<String>> {
    let (head_row, rows) =
        existing.split_first().map_or((head, &[][..]), |(row, rest)| (row.as_str(), rest));
    let kept = rows.iter().filter(|row| !row.trim_end().ends_with(OWNED_ITEM_MARK));
    let indent = list_indent(kept.clone())?;
    let present: BTreeSet<&str> = kept
        .clone()
        .map(|row| {
            let value = row.trim_start().trim_start_matches(LIST_ITEM_MARK);
            let value = value.split_once(YAML_COMMENT_LINE).map_or(value, |(value, _)| value);
            value.trim().trim_matches(KEY_QUOTES)
        })
        .collect();
    let owned = items
        .iter()
        .filter(|item| !present.contains(item.as_str()))
        .map(|item| {
            let quoted = serde_json::to_string(item).map_err(|_| Unavailable::Invalid)?;
            Ok(format!("{:indent$}{LIST_ITEM_PREFIX}{quoted}{OWNED_ITEM_MARK}", ""))
        })
        .collect::<Section<Vec<_>>>()?;
    let rows = kept.cloned().chain(owned).collect::<Vec<_>>();
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    Ok([vec![head_row.to_owned()], rows].concat())
}

fn upsert_text(
    text: &str,
    separator: char,
    key: &str,
    head: &str,
    items: Option<&BTreeSet<String>>,
) -> Section<String> {
    let ini = separator == NPMRC_SEPARATOR;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let scope = lines.iter().take_while(|row| !row.trim_start().starts_with(SECTION_OPEN)).count();
    let flow = lines
        .iter()
        .map(|row| row.trim())
        .find(|row| !row.is_empty() && !row.starts_with(YAML_COMMENT_LINE))
        .is_some_and(|row| row.starts_with(FLOW_OPEN));
    if !ini && (scope < lines.len() || flow) {
        return Err(Unavailable::Unmergeable);
    }
    let found =
        lines.iter().take(scope).position(|row| top_level(row, separator, key)).map(|index| {
            let list = items.is_some();
            let rows = &lines[index + 1..scope];
            let reach = rows
                .iter()
                .take_while(|row| continues(row, list) || (list && skippable(row)))
                .collect::<Vec<_>>();
            let span = reach.iter().rposition(|row| continues(row, list)).map_or(0, |at| at + 1);
            (index, index + 1 + span)
        });
    let inline = found.is_some_and(|(index, _)| inline_value(&lines[index], separator));
    let entry = match (items, found) {
        (Some(items), _) if inline && !items.is_empty() => return Err(Unavailable::Unmergeable),
        (Some(_), Some((index, end))) if inline => lines[index..end].to_vec(),
        (Some(items), found) => {
            let existing = found.map_or(&[][..], |(index, end)| &lines[index..end]);
            merged_list(head, existing, items)?
        }
        (None, Some((index, end))) => {
            if end > index + 1 {
                return Err(Unavailable::Unmergeable);
            }
            vec![format!("{head}{}", trailing_comment(&lines[index], separator))]
        }
        (None, None) => vec![head.to_owned()],
    };
    let range = found.map_or(scope..scope, |(index, end)| index..end);
    lines.splice(range, entry);
    let newline = if text.contains(CRLF) { CRLF } else { LF };
    Ok(format!("{}{newline}", lines.join(newline)))
}

fn upsert_file(
    context: &ExportContext,
    path: &str,
    separator: char,
    key: &str,
    head: &str,
    notes: &[ConfigNote],
) -> Section<ConfigFile> {
    context.readable(path)?;
    let content = upsert_text(context.text(path), separator, key, head, None)?;
    context.file(path, content, notes)
}

fn pnpm_config(
    context: &ExportContext,
    minutes: u32,
    excluded: &BTreeSet<String>,
) -> Section<ConfigFile> {
    context.readable(PNPM_CONFIG_PATH)?;
    let head = format!("{PNPM_KEY}: {minutes}");
    let aged = upsert_text(context.text(PNPM_CONFIG_PATH), YAML_SEPARATOR, PNPM_KEY, &head, None)?;
    let head = format!("{PNPM_EXCLUDE_KEY}:");
    let content = upsert_text(&aged, YAML_SEPARATOR, PNPM_EXCLUDE_KEY, &head, Some(excluded))?;
    let user_text = aged
        .lines()
        .filter(|row| {
            !(row.trim_start().starts_with(LIST_ITEM_MARK)
                && row.trim_end().ends_with(OWNED_ITEM_MARK))
        })
        .collect::<Vec<_>>()
        .join(LF);
    let expected: BTreeSet<String> = exclusions(&user_text)?.union(excluded).cloned().collect();
    if exclusions(&content)? != expected {
        return Err(Unavailable::Invalid);
    }
    context.file(PNPM_CONFIG_PATH, content, &[])
}

fn exclusions(text: &str) -> Section<BTreeSet<String>> {
    let document: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|_| Unavailable::Invalid)?;
    match document.get(PNPM_EXCLUDE_KEY) {
        None | Some(serde_yaml::Value::Null) => Ok(BTreeSet::new()),
        Some(serde_yaml::Value::Sequence(entries)) => entries
            .iter()
            .map(|entry| entry.as_str().map(str::to_owned).ok_or(Unavailable::Unmergeable))
            .collect(),
        Some(_) => Err(Unavailable::Invalid),
    }
}

fn cargo_config(context: &ExportContext, days: u32) -> Section<ConfigFile> {
    let mut document = context.toml(CARGO_CONFIG_PATH)?;
    document
        .entry("registry")
        .or_insert_with(table)
        .as_table_mut()
        .ok_or(Unavailable::Unmergeable)?
        .insert("global-min-publish-age", value(format!("{days} days")));
    context.file(CARGO_CONFIG_PATH, document.to_string(), &UNVERIFIED_CARGO)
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
) -> Section<ConfigFile> {
    context.readable(DEPENDABOT_PATH)?;
    if context.existing.contains_key(DEPENDABOT_PATH) {
        return Err(Unavailable::Unmergeable);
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
        .map_err(|_| Unavailable::Invalid)?;
    context.file(DEPENDABOT_PATH, content, &DEPENDABOT_NOTES)
}

fn osv_config(context: &ExportContext, waivers: &[Waiver<'_>]) -> Section<ConfigFile> {
    let mut document = context.toml(OSV_CONFIG_PATH)?;
    let ignored = document
        .entry("IgnoredVulns")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or(Unavailable::Unmergeable)?;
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
        let entry = ignored.get_mut(index).ok_or(Unavailable::Unmergeable)?;
        entry.insert("ignoreUntil", value(waiver.until));
        entry.insert("reason", value(waiver.policy.reason.as_str()));
    }
    context.file(OSV_CONFIG_PATH, document.to_string(), &[])
}

fn ignored_id(item: &Value) -> Option<&str> {
    item.as_str().or_else(|| item.as_inline_table()?.get("id")?.as_str())
}

fn exported_entry(item: &Value) -> bool {
    item.as_inline_table()
        .and_then(|entry| entry.get("reason")?.as_str())
        .and_then(|reason| reason.strip_suffix(OWNED_REASON_SUFFIX))
        .and_then(|reason| reason.rsplit_once(OWNED_REASON_PREFIX))
        .is_some_and(|(_, date)| date.parse::<NaiveDate>().is_ok())
}

fn existing_ignore(document: &mut DocumentMut) -> Option<&mut Array> {
    document.get_mut("advisories")?.as_table_mut()?.get_mut("ignore")?.as_array_mut()
}

fn deny_config(context: &ExportContext, waivers: &[Waiver<'_>]) -> Section<Option<ConfigFile>> {
    let mut document = context.toml(DENY_CONFIG_PATH)?;
    if let Some(ignore) = existing_ignore(&mut document) {
        ignore.retain(|item| !exported_entry(item));
    }
    if !waivers.is_empty() {
        let ignore = document
            .entry("advisories")
            .or_insert_with(table)
            .as_table_mut()
            .ok_or(Unavailable::Unmergeable)?
            .entry("ignore")
            .or_insert_with(|| value(Array::new()))
            .as_array_mut()
            .ok_or(Unavailable::Unmergeable)?;
        for waiver in waivers {
            if ignore.iter().any(|item| ignored_id(item) == Some(waiver.advisory)) {
                continue;
            }
            let mut entry = InlineTable::new();
            entry.insert("id", waiver.advisory.into());
            entry.insert(
                "reason",
                format!(
                    "{}{OWNED_REASON_PREFIX}{}{OWNED_REASON_SUFFIX}",
                    waiver.policy.reason, waiver.until
                )
                .into(),
            );
            ignore.push(Value::InlineTable(entry));
        }
    }
    let content = document.to_string();
    let unchanged =
        context.existing.get(DENY_CONFIG_PATH).map_or(waivers.is_empty(), |text| *text == content);
    (!unchanged).then(|| context.file(DENY_CONFIG_PATH, content, &DENY_NOTES)).transpose()
}

fn active_waivers(state: &DependencyPolicyState, today: i64) -> Section<Vec<Waiver<'_>>> {
    state
        .policies
        .iter()
        .filter(|policy| {
            policy.kind == PolicyKind::Waiver
                && policy.head_kind != PolicyKind::Waiver
                && policy.ecosystem.rewrites_manifests()
                && is_active(policy, today)
        })
        .map(|policy| {
            let (advisory, until) =
                policy.advisory.as_deref().zip(policy.until_day).ok_or(Unavailable::Invalid)?;
            Ok(Waiver { policy, advisory, until: expiry(until)? })
        })
        .collect()
}

fn refuse_scoped(state: &DependencyPolicyState, today: i64) -> Section<()> {
    state
        .policies
        .iter()
        .find(|policy| {
            policy.manifest.is_some()
                && policy.ecosystem.rewrites_manifests()
                && policy.kind != PolicyKind::Defer
                && policy.head_kind != PolicyKind::Waiver
                && is_active(policy, today)
        })
        .map_or(Ok(()), |policy| Err(Unavailable::Scoped { package: policy.package.clone() }))
}

fn section(tool: ConfigTool, files: Section<Vec<ConfigFile>>) -> ConfigSection {
    match files {
        Ok(files) => ConfigSection { tool, files, unavailable: None },
        Err(reason) => ConfigSection { tool, files: Vec::new(), unavailable: Some(reason) },
    }
}

fn waiver_files(
    context: &ExportContext,
    state: &DependencyPolicyState,
    today: i64,
) -> Section<Vec<ConfigFile>> {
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
        files.extend(deny_config(context, &cargo)?);
    }
    let accepted = state
        .policies
        .iter()
        .any(|policy| policy.head_kind == PolicyKind::Waiver && is_active(policy, today));
    if accepted {
        if files.is_empty() {
            return Err(Unavailable::AcceptedRisk);
        }
        files.iter_mut().for_each(|file| file.notes.push(ConfigNote::AcceptedRiskLeftOut));
    }
    Ok(files)
}

fn single(tool: ConfigTool, file: Section<ConfigFile>) -> ConfigSection {
    section(tool, file.map(|file| vec![file]))
}

pub fn export(
    state: &DependencyPolicyState,
    context: &ExportContext,
    today: i64,
) -> Vec<ConfigSection> {
    let mut sections = Vec::new();
    if context.has(Ecosystem::CratesIo) {
        let days = state.cooldown.days_for(Ecosystem::CratesIo);
        sections.push(single(ConfigTool::Cargo, cargo_config(context, days)));
    }
    if context.has(Ecosystem::Npm) {
        let days = state.cooldown.days_for(Ecosystem::Npm);
        let excluded = if state.cooldown.security_bypass {
            context.advisory_packages.clone()
        } else {
            BTreeSet::new()
        };
        let pnpm = days
            .checked_mul(MINUTES_PER_DAY)
            .ok_or(Unavailable::Invalid)
            .and_then(|minutes| pnpm_config(context, minutes, &excluded));
        let npmrc = upsert_file(
            context,
            NPMRC_PATH,
            NPMRC_SEPARATOR,
            NPMRC_KEY,
            &format!("{NPMRC_KEY}={days}"),
            &UNVERIFIED,
        );
        let yarn = upsert_file(
            context,
            YARN_CONFIG_PATH,
            YAML_SEPARATOR,
            YARN_KEY,
            &format!("{YARN_KEY}: {days}d"),
            &UNVERIFIED,
        );
        sections.push(single(ConfigTool::Pnpm, pnpm));
        sections.push(single(ConfigTool::Npm, npmrc));
        sections.push(single(ConfigTool::Yarn, yarn));
    }
    if !context.ecosystems.is_empty() {
        let dependabot =
            refuse_scoped(state, today).and_then(|()| dependabot(context, state, today));
        sections.push(single(ConfigTool::Dependabot, dependabot));
    }
    let waivers = waiver_files(context, state, today);
    if !matches!(&waivers, Ok(files) if files.is_empty()) {
        sections.push(section(ConfigTool::Waivers, waivers));
    }
    sections
}
