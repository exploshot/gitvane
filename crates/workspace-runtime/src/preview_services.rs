use std::collections::{BTreeMap, BTreeSet};

use git_engine::RevisionBlobReader;
use serde_json::{Map, Value};
use shared_types::microvm::{GuestArchitecture, host_guest_architecture};
use shared_types::preview::{PreviewRejection, command_words, validate_preview_path};
use shared_types::preview_images::PreviewImageReference;
use shared_types::preview_recipe::{
    MAX_PREVIEW_RECIPE_FILES, PreviewRecipeFile, preview_recipe_name,
};
use shared_types::preview_services::{
    MAX_PREVIEW_PLAN_ENTRIES, MAX_PREVIEW_PLAN_VALUE_BYTES, MAX_PREVIEW_PUBLISHED_PORTS,
    PreviewDependencyCondition, PreviewPlanBuild, PreviewPlanDependency, PreviewPlanFrontend,
    PreviewPlanHealthcheck, PreviewPlanMount, PreviewPlanPart, PreviewPlanPort, PreviewPlanService,
    PreviewPlanSource, PreviewPlanValue, PreviewServiceLimits, PreviewServicePlan,
    PreviewServiceRefusal as Refusal,
};

use crate::preview::host_total_memory_bytes;
use crate::preview_build::dockerfile_bases;
use crate::preview_image_source::{ImageBuild, image_repository};
use crate::preview_recipe::{compose_document, container_port, fingerprint, join, read, within};

const MAX_CONTAINER_NAME_BYTES: usize = 63;
const FILLED_SETTINGS: [&str; 4] = ["environment", "command", "entrypoint", "healthcheck"];
const DOTENV: &str = ".env";
const DOCKERFILE: &str = "Dockerfile";
const BUILD_CONTEXT: &str = ".";
const BUILT_IMAGE_PREFIX: &str = "gitvane-built/";
const ENVIRONMENT: &str = "environment";
const OPEN_MARK: char = '\0';
const PRIVATE_BUILD_SETTINGS: [&str; 4] =
    ["secrets", "ssh", "additional_contexts", "dockerfile_inline"];
const EXTENSION_PREFIX: &str = "x-";
const CONTAINER_SOCKETS: [&str; 3] = ["docker.sock", "podman.sock", "containerd.sock"];
const DEVICE_SETTINGS: [&str; 4] = ["devices", "gpus", "device_cgroup_rules", "runtime"];
const NAMESPACE_SETTINGS: [&str; 5] = ["pid", "ipc", "uts", "userns_mode", "cgroup"];
const OWN_NAMESPACES: [&str; 2] = ["private", "shareable"];
const OWN_NETWORKS: [&str; 3] = ["bridge", "default", "none"];
const UNDERSTOOD_SETTINGS: [&str; 38] = [
    "annotations",
    "build",
    "cap_drop",
    "command",
    "container_name",
    "cpu_shares",
    "cpus",
    "deploy",
    "depends_on",
    "entrypoint",
    "env_file",
    "environment",
    "expose",
    "healthcheck",
    "hostname",
    "image",
    "init",
    "labels",
    "logging",
    "mem_limit",
    "mem_reservation",
    "networks",
    "pids_limit",
    "platform",
    "ports",
    "pull_policy",
    "read_only",
    "restart",
    "shm_size",
    "stdin_open",
    "stop_grace_period",
    "stop_signal",
    "tmpfs",
    "tty",
    "ulimits",
    "user",
    "volumes",
    "working_dir",
];
const DURATION_UNITS: [(&str, u64); 4] = [("ms", 1), ("s", 1000), ("m", 60_000), ("h", 3_600_000)];
const SIZE_UNITS: [(&str, u64); 7] = [
    ("kb", 1 << 10),
    ("mb", 1 << 20),
    ("gb", 1 << 30),
    ("k", 1 << 10),
    ("m", 1 << 20),
    ("g", 1 << 30),
    ("b", 1),
];

pub struct ServicePlanning {
    pub plan: PreviewServicePlan,
    pub files: Vec<PreviewRecipeFile>,
    pub declared: BTreeMap<String, PreviewPlanFrontend>,
}

fn unset_variables(refusals: &Refusals) -> Vec<String> {
    refusals
        .0
        .iter()
        .filter_map(|refusal| match refusal {
            Refusal::MissingVariable(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
struct Refusals(Vec<Refusal>);

impl Refusals {
    fn add(&mut self, refusal: Refusal) {
        if !self.0.contains(&refusal) {
            self.0.push(refusal);
        }
    }

    fn readable<T>(&mut self, value: Option<T>) -> Option<T> {
        if value.is_none() {
            self.add(Refusal::Unreadable);
        }
        value
    }
}

struct Declared<'document> {
    volumes: Option<&'document Map<String, Value>>,
    networks: Option<&'document Map<String, Value>>,
}

impl Declared<'_> {
    fn check(
        declared: Option<&Map<String, Value>>,
        name: &str,
        refusals: &mut Refusals,
    ) -> Option<()> {
        let body = declared?.get(name)?;
        let set = |key: &str| body.get(key).is_some_and(|value| !is_unset(value));
        if set("external") {
            refusals.add(Refusal::External);
        }
        if set("driver_opts") {
            refusals.add(Refusal::UnsupportedSetting("driver_opts".to_owned()));
        }
        if body.get("driver").and_then(Value::as_str) == Some("host") {
            refusals.add(Refusal::HostNamespace);
        }
        Some(())
    }
}

struct Source<'reader, 'repository> {
    reader: &'reader RevisionBlobReader<'repository>,
    directory: &'reader str,
    variables: BTreeMap<String, String>,
    filled: BTreeMap<String, String>,
    files: Vec<PreviewRecipeFile>,
    scripted: bool,
}

impl Source<'_, '_> {
    fn tracked_file(&mut self, path: &str) -> Result<Option<String>, PreviewRejection> {
        let text = read(self.reader, path)?;
        if let Some(text) = &text {
            let file = fingerprint(path, text);
            if !self.files.contains(&file) {
                self.files.push(file);
            }
        }
        Ok(text)
    }
}

fn is_unset(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

#[derive(Default)]
pub struct ServiceInputs {
    pub builds: BTreeMap<String, ImageBuild>,
    pub values: BTreeMap<String, String>,
    pub script: Option<String>,
}

pub(crate) fn assignments(text: &str) -> impl Iterator<Item = (String, String)> + '_ {
    text.lines().filter_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        let (name, value) = line.split_once('=').filter(|_| !line.starts_with('#'))?;
        let value = value.trim();
        let quoted = ['"', '\''].into_iter().find_map(|quote| {
            value.strip_prefix(quote)?.split_once(quote).map(|(inside, _)| inside)
        });
        let plain = value.split_once(" #").map_or(value, |(before, _)| before.trim_end());
        Some((name.trim().to_owned(), quoted.map_or(plain, |inside| inside).to_owned()))
    })
}

fn variable_byte(character: &char) -> bool {
    character.is_ascii_alphanumeric() || *character == '_'
}

pub(crate) fn interpolate(
    text: &str,
    variables: &BTreeMap<String, String>,
    missing: &mut BTreeSet<String>,
) -> Option<String> {
    let limit = text.len().max(MAX_PREVIEW_PLAN_VALUE_BYTES);
    let mut output = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('$') {
        if output.len() > limit {
            return None;
        }
        output.push_str(before);
        if let Some(after) = after.strip_prefix('$') {
            output.push('$');
            rest = after;
            continue;
        }
        let (expression, braced) = match after.strip_prefix('{') {
            Some(braced) => {
                let (inside, after) = braced.split_once('}')?;
                if inside.contains('{') {
                    return None;
                }
                rest = after;
                (inside, true)
            }
            None => {
                let (name, after) = after.split_at(after.chars().take_while(variable_byte).count());
                rest = after;
                (name, false)
            }
        };
        let (name, operator) =
            expression.split_at(expression.chars().take_while(variable_byte).count());
        if name.is_empty() {
            if braced {
                return None;
            }
            output.push('$');
            continue;
        }
        let set = variables.get(name);
        let filled = set.filter(|value| !value.is_empty());
        let (value, fallback) = if operator.is_empty() {
            (set, None)
        } else if let Some(argument) = operator.strip_prefix(":-") {
            (filled, Some(argument))
        } else if let Some(argument) = operator.strip_prefix('-') {
            (set, Some(argument))
        } else if operator.starts_with(":?") {
            (filled, None)
        } else if operator.starts_with('?') {
            (set, None)
        } else if let Some(argument) = operator.strip_prefix(":+") {
            output.push_str(filled.map_or("", |_| argument));
            continue;
        } else {
            let argument = operator.strip_prefix('+')?;
            output.push_str(set.map_or("", |_| argument));
            continue;
        };
        match value.map(String::as_str).or(fallback) {
            Some(value) => output.push_str(value),
            None => {
                missing.insert(name.to_owned());
            }
        }
    }
    output.push_str(rest);
    (output.len() <= limit).then_some(output)
}

fn interpolate_values(
    value: &mut Value,
    variables: &BTreeMap<String, String>,
    missing: &mut BTreeSet<String>,
) -> Option<()> {
    match value {
        Value::String(text) => *text = interpolate(text, variables, missing)?,
        Value::Array(list) => {
            for entry in list {
                interpolate_values(entry, variables, missing)?;
            }
        }
        Value::Object(map) => {
            for entry in map.values_mut() {
                interpolate_values(entry, variables, missing)?;
            }
        }
        _ => {}
    }
    Some(())
}

fn open_variable(name: &str) -> String {
    format!("{OPEN_MARK}{name}{OPEN_MARK}")
}

fn interpolate_body(body: &mut Value, source: &Source<'_, '_>) -> Option<BTreeSet<String>> {
    let mut missing = BTreeSet::new();
    let Some(settings) = body.as_object_mut() else {
        interpolate_values(body, &source.variables, &mut missing)?;
        return Some(missing);
    };
    for (key, value) in settings {
        let held = match FILLED_SETTINGS.contains(&key.as_str()) {
            true => &source.filled,
            false => &source.variables,
        };
        if !source.scripted || key != ENVIRONMENT {
            interpolate_values(value, held, &mut missing)?;
            continue;
        }
        let mut open = BTreeSet::new();
        interpolate_values(&mut value.clone(), held, &mut open)?;
        let mut variables = held.clone();
        variables.extend(open.into_iter().map(|name| {
            let marked = open_variable(&name);
            (name, marked)
        }));
        interpolate_values(value, &variables, &mut missing)?;
    }
    Some(missing)
}

fn inferred_build(
    source: &mut Source<'_, '_>,
    builds: &BTreeMap<String, ImageBuild>,
    body: &Value,
) -> Result<Value, PreviewRejection> {
    let mut body = body.clone();
    let Some(settings) = body.as_object_mut() else { return Ok(body) };
    if settings.contains_key("build") {
        return Ok(body);
    }
    let image = settings.get("image").and_then(Value::as_str);
    let Some(found) = image.and_then(|image| builds.get(image_repository(image))) else {
        return Ok(body);
    };
    for file in std::iter::once(&found.dockerfile).chain(&found.source) {
        source.tracked_file(file)?;
    }
    let climb = |directory: &str| {
        let depth = directory.split('/').filter(|part| *part != ".").count();
        "../".repeat(depth)
    };
    let context = format!("{}{}", climb(source.directory), found.context);
    let dockerfile = match found.dockerfile.strip_prefix(&join(&found.context, "")) {
        Some(inside) => inside.to_owned(),
        None => format!("{}{}", climb(&found.context), found.dockerfile),
    };
    let args: Map<String, Value> =
        found.args.iter().map(|(name, value)| (name.clone(), value.clone().into())).collect();
    let mut build = Map::from_iter([
        ("context".to_owned(), Value::from(context)),
        ("dockerfile".to_owned(), Value::from(dockerfile)),
        ("args".to_owned(), Value::Object(args)),
    ]);
    if let Some(target) = &found.target {
        build.insert("target".to_owned(), target.clone().into());
    }
    settings.insert("build".to_owned(), Value::Object(build));
    Ok(body)
}

type Environment = Vec<(String, PreviewPlanValue)>;
type OpenEnvironment = Vec<(String, Vec<PreviewPlanPart>)>;

fn open_values(
    environment: Environment,
    refusals: &mut Refusals,
) -> (Environment, OpenEnvironment) {
    let (marked, set): (Vec<_>, Vec<_>) =
        environment.into_iter().partition(|(_, value)| value.expose().contains(OPEN_MARK));
    let open = marked
        .into_iter()
        .map(|(name, value)| {
            let parts = value
                .expose()
                .split(OPEN_MARK)
                .enumerate()
                .filter(|(index, part)| index % 2 == 1 || !part.is_empty())
                .map(|(index, part)| match index % 2 {
                    0 => PreviewPlanPart::Text(PreviewPlanValue::new(part.to_owned())),
                    _ => {
                        if !preview_recipe_name(part) {
                            refusals.add(Refusal::Unreadable);
                        }
                        PreviewPlanPart::Variable(part.to_owned())
                    }
                })
                .collect();
            (name, parts)
        })
        .collect();
    (set, open)
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn quantity(value: &Value, units: &[(&str, u64)]) -> Option<u64> {
    if let Some(number) = value.as_u64() {
        return Some(number);
    }
    let mut rest = value.as_str()?.trim().to_ascii_lowercase();
    let mut total = 0u64;
    while !rest.is_empty() {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let number: u64 = rest.get(..digits)?.parse().ok()?;
        let tail = rest.get(digits..)?;
        let (unit, factor) = units
            .iter()
            .filter(|(unit, _)| tail.starts_with(unit))
            .max_by_key(|(unit, _)| unit.len())?;
        total = total.checked_add(number.checked_mul(*factor)?)?;
        rest = tail.get(unit.len()..)?.to_owned();
    }
    Some(total)
}

fn words(value: &Value) -> Option<Vec<PreviewPlanValue>> {
    let words = match value {
        Value::String(line) => command_words(line)?,
        Value::Array(list) => list.iter().map(scalar).collect::<Option<_>>()?,
        _ => return None,
    };
    let bounded = words.len() <= MAX_PREVIEW_PLAN_ENTRIES
        && words.iter().all(|word| word.len() <= MAX_PREVIEW_PLAN_VALUE_BYTES);
    bounded.then(|| words.into_iter().map(PreviewPlanValue::new).collect())
}

fn refuse_settings(body: &Map<String, Value>, refusals: &mut Refusals) {
    for (key, value) in body.iter().filter(|(_, value)| !is_unset(value)) {
        let key = key.as_str();
        if DEVICE_SETTINGS.contains(&key) {
            refusals.add(Refusal::Devices);
        } else if key == "extends" {
            refusals.add(Refusal::Extends);
        } else if key == "privileged" {
            refusals.add(Refusal::Privileged);
        } else if key == "profiles" {
            refusals.add(Refusal::Profile);
        } else if NAMESPACE_SETTINGS.contains(&key) {
            if !value.as_str().is_some_and(|value| OWN_NAMESPACES.contains(&value)) {
                refusals.add(Refusal::HostNamespace);
            }
        } else if key == "network_mode" {
            match value.as_str() {
                Some(mode) if OWN_NETWORKS.contains(&mode) => {}
                _ => refusals.add(Refusal::HostNamespace),
            }
        } else if !UNDERSTOOD_SETTINGS.contains(&key) && !key.starts_with(EXTENSION_PREFIX) {
            refusals.add(match preview_recipe_name(key) {
                true => Refusal::UnsupportedSetting(key.to_owned()),
                false => Refusal::Unreadable,
            });
        }
    }
}

fn platform_fits(platform: &str) -> bool {
    match host_guest_architecture() {
        Some(GuestArchitecture::Aarch64) => ["linux/arm64", "linux/arm64/v8"].contains(&platform),
        Some(GuestArchitecture::X86_64) => platform == "linux/amd64",
        None => false,
    }
}

struct Planned {
    image: String,
    build: Option<PreviewPlanBuild>,
}

fn build_arguments(
    source: &Source<'_, '_>,
    value: Option<&Value>,
) -> Vec<(String, PreviewPlanValue)> {
    let entries: Vec<(String, Option<String>)> = match value {
        Some(Value::Object(map)) => {
            map.iter().map(|(name, value)| (name.clone(), scalar(value))).collect()
        }
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .map(|entry| match entry.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None => (entry.to_owned(), None),
            })
            .collect(),
        _ => Vec::new(),
    };
    entries
        .into_iter()
        .take(MAX_PREVIEW_PLAN_ENTRIES)
        .filter_map(|(name, value)| {
            let value = value.or_else(|| source.variables.get(&name).cloned())?;
            Some((name, PreviewPlanValue::new(value)))
        })
        .collect()
}

fn build(
    source: &mut Source<'_, '_>,
    value: &Value,
    refusals: &mut Refusals,
) -> Result<Option<PreviewPlanBuild>, PreviewRejection> {
    let settings = value.as_object();
    for key in settings.into_iter().flat_map(Map::keys) {
        if PRIVATE_BUILD_SETTINGS.contains(&key.as_str()) {
            refusals.add(Refusal::UnsupportedSetting(format!("build.{key}")));
        }
    }
    let written = |key: &str| settings.and_then(|map| map.get(key)?.as_str());
    let context = match value.as_str().or_else(|| written("context")) {
        Some(context) => context,
        None => BUILD_CONTEXT,
    };
    if context.contains("://") || context.starts_with("git@") {
        refusals.add(Refusal::RemoteBuild);
        return Ok(None);
    }
    let dockerfile = match written("dockerfile") {
        Some(dockerfile) => dockerfile,
        None => DOCKERFILE,
    };
    let context = within(source.directory, context);
    let inside = context.and_then(|context| {
        let dockerfile = within(&context, dockerfile)?;
        Some((context, dockerfile))
    });
    let Some((context, path)) = inside else {
        refusals.add(Refusal::OutsideRepository);
        return Ok(None);
    };
    let Some(text) = source.tracked_file(&path)? else {
        refusals.add(Refusal::MissingDockerfile(path));
        return Ok(None);
    };
    let args = build_arguments(source, settings.and_then(|map| map.get("args")));
    let given =
        args.iter().map(|(name, value)| (name.clone(), value.expose().to_owned())).collect();
    let bases = match dockerfile_bases(&text, &given) {
        Ok(bases) => bases,
        Err(refusal) => {
            refusals.add(refusal);
            return Ok(None);
        }
    };
    let Some(dockerfile) = path.strip_prefix(&join(&context, "")) else {
        refusals.add(Refusal::UnsupportedSetting("build.dockerfile".to_owned()));
        return Ok(None);
    };
    let dockerfile = dockerfile.to_owned();
    let target = written("target").map(str::to_owned);
    Ok(Some(PreviewPlanBuild { context, dockerfile, args, target, bases }))
}

fn image(
    source: &mut Source<'_, '_>,
    name: &str,
    body: &Map<String, Value>,
    refusals: &mut Refusals,
) -> Result<Option<Planned>, PreviewRejection> {
    if body.get("platform").and_then(Value::as_str).is_some_and(|value| !platform_fits(value)) {
        refusals.add(Refusal::Platform);
    }
    let image = body.get("image").and_then(Value::as_str).filter(|image| !image.is_empty());
    if let Some(value) = body.get("build").filter(|value| !is_unset(value)) {
        let image = match image {
            Some(image) => image.to_owned(),
            None => format!("{BUILT_IMAGE_PREFIX}{name}"),
        };
        let build = build(source, value, refusals)?;
        return Ok(build.map(|build| Planned { image, build: Some(build) }));
    }
    match image {
        None => refusals.add(Refusal::NoImage),
        Some(image) if refusals.0.is_empty() && PreviewImageReference::parse(image).is_none() => {
            refusals.add(Refusal::UnsupportedSetting("image".to_owned()));
        }
        Some(_) => {}
    }
    Ok(image.map(|image| Planned { image: image.to_owned(), build: None }))
}

fn memory(body: &Map<String, Value>, refusals: &mut Refusals) -> Option<u64> {
    let mut limit = body.get("mem_limit");
    if let Some(deploy) = body.get("deploy").and_then(Value::as_object) {
        for (key, value) in deploy {
            let single = key == "replicas" && value.as_u64() == Some(1);
            if key != "resources" && !single {
                refusals.add(Refusal::Swarm);
            }
        }
        let resources = deploy.get("resources");
        if resources.and_then(|found| found.get("reservations")?.get("devices")).is_some() {
            refusals.add(Refusal::Devices);
        }
        limit = resources.and_then(|found| found.get("limits")?.get("memory")).or(limit);
    }
    refusals.readable(quantity(limit?, &SIZE_UNITS))
}

fn environment(
    source: &mut Source<'_, '_>,
    body: &Map<String, Value>,
    refusals: &mut Refusals,
) -> Result<Vec<(String, PreviewPlanValue)>, PreviewRejection> {
    let mut variables = BTreeMap::new();
    let files = match body.get("env_file") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => list.iter().collect(),
        Some(file) => vec![file],
    };
    if files.len() > MAX_PREVIEW_RECIPE_FILES {
        refusals.add(Refusal::OverLimit);
        return Ok(Vec::new());
    }
    for file in files {
        let path = file.as_str().or_else(|| file.get("path").and_then(Value::as_str));
        let required = file.get("required").and_then(Value::as_bool) != Some(false);
        let Some(path) = refusals.readable(path) else { continue };
        let Some(path) = within(source.directory, path) else {
            refusals.add(Refusal::OutsideRepository);
            continue;
        };
        if path == "." || validate_preview_path(&path).is_err() {
            refusals.add(Refusal::Unreadable);
            continue;
        }
        match source.tracked_file(&path)? {
            Some(text) => variables.extend(assignments(&text)),
            None if required => refusals.add(Refusal::MissingEnvironmentFile),
            None => {}
        }
    }
    let entries: Vec<(String, Option<String>)> = match body.get("environment") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(map)) => {
            map.iter().map(|(name, value)| (name.clone(), scalar(value))).collect()
        }
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .map(|entry| match entry.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None => (entry.to_owned(), None),
            })
            .collect(),
        Some(_) => {
            refusals.add(Refusal::Unreadable);
            Vec::new()
        }
    };
    for (name, value) in entries {
        let value = value.or_else(|| source.filled.get(&name).cloned()).or_else(|| {
            (source.scripted && preview_recipe_name(&name)).then(|| open_variable(&name))
        });
        match value {
            Some(value) => {
                variables.insert(name, value);
            }
            None if preview_recipe_name(&name) => refusals.add(Refusal::MissingVariable(name)),
            None => refusals.add(Refusal::Unreadable),
        }
    }
    let bounded = variables.len() <= MAX_PREVIEW_PLAN_ENTRIES
        && variables.values().all(|value| value.len() <= MAX_PREVIEW_PLAN_VALUE_BYTES);
    if !bounded {
        refusals.add(Refusal::OverLimit);
    }
    Ok(variables.into_iter().map(|(name, value)| (name, PreviewPlanValue::new(value))).collect())
}

fn dependencies(
    body: &Map<String, Value>,
    services: &Map<String, Value>,
    refusals: &mut Refusals,
) -> Vec<PreviewPlanDependency> {
    let entries: Vec<(&str, Option<&Value>)> = match body.get("depends_on") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(map)) => {
            map.iter().map(|(name, value)| (name.as_str(), Some(value))).collect()
        }
        Some(Value::Array(list)) => {
            list.iter().filter_map(Value::as_str).map(|name| (name, None)).collect()
        }
        Some(_) => {
            refusals.add(Refusal::Unreadable);
            Vec::new()
        }
    };
    let mut dependencies = Vec::new();
    for (service, settings) in entries {
        let optional = settings
            .is_some_and(|found| found.get("required").and_then(Value::as_bool) == Some(false));
        if optional && !services.contains_key(service) {
            continue;
        }
        let condition = match settings.and_then(|found| found.get("condition")?.as_str()) {
            None | Some("service_started") => PreviewDependencyCondition::Started,
            Some("service_healthy") => PreviewDependencyCondition::Healthy,
            Some("service_completed_successfully") => PreviewDependencyCondition::Completed,
            Some(_) => {
                refusals.add(Refusal::Unreadable);
                continue;
            }
        };
        dependencies.push(PreviewPlanDependency { service: service.to_owned(), condition });
    }
    dependencies
}

fn healthcheck(
    body: &Map<String, Value>,
    refusals: &mut Refusals,
) -> Option<PreviewPlanHealthcheck> {
    let check = body.get("healthcheck")?;
    let none = || PreviewPlanHealthcheck {
        test: vec![PreviewPlanValue::new("NONE".to_owned())],
        interval_millis: None,
        timeout_millis: None,
        start_period_millis: None,
        retries: None,
    };
    if check.get("disable").and_then(Value::as_bool) == Some(true) {
        return Some(none());
    }
    let test = match check.get("test")? {
        Value::String(line) => Some(vec![
            PreviewPlanValue::new("CMD-SHELL".to_owned()),
            PreviewPlanValue::new(line.clone()),
        ]),
        test => words(test),
    };
    let test = refusals.readable(test)?;
    if test.first().is_some_and(|word| word.expose() == "NONE") {
        return Some(none());
    }
    let mut duration = |key: &str| {
        let value = check.get(key)?;
        refusals.readable(quantity(value, &DURATION_UNITS))
    };
    let interval_millis = duration("interval");
    let timeout_millis = duration("timeout");
    let start_period_millis = duration("start_period");
    let retries = check
        .get("retries")
        .and_then(|value| refusals.readable(scalar(value).and_then(|count| count.parse().ok())));
    Some(PreviewPlanHealthcheck {
        test,
        interval_millis,
        timeout_millis,
        start_period_millis,
        retries,
    })
}

fn port(value: &Value) -> Option<PreviewPlanPort> {
    let container = container_port(value)?;
    let published = match value {
        Value::String(text) => {
            let text = text.split_once('/').map_or(text.as_str(), |(port, _)| port);
            let host = text.rsplit_once(':').map(|(host, _)| host);
            host.and_then(|host| host.rsplit(':').next()?.parse().ok())
        }
        Value::Object(map) => map.get("published").and_then(|port| scalar(port)?.parse().ok()),
        _ => None,
    };
    Some(PreviewPlanPort { container, published })
}

fn ports(body: &Map<String, Value>, refusals: &mut Refusals) -> Vec<PreviewPlanPort> {
    let mut ports = Vec::new();
    for key in ["ports", "expose"] {
        let entries = body.get(key).and_then(Value::as_array).into_iter().flatten();
        for value in entries.take(MAX_PREVIEW_PLAN_ENTRIES) {
            let udp = value.as_str().is_some_and(|text| text.ends_with("/udp"));
            match port(value).filter(|_| !udp) {
                Some(found) if key == "ports" => ports.push(found),
                Some(found) => ports.push(PreviewPlanPort { published: None, ..found }),
                None => refusals.add(Refusal::UnsupportedSetting(key.to_owned())),
            }
        }
    }
    ports
}

fn container_name(name: &str) -> bool {
    preview_recipe_name(name)
        && name.len() <= MAX_CONTAINER_NAME_BYTES
        && name.starts_with(|first: char| first.is_ascii_alphanumeric())
}

fn inside_container(target: &str) -> bool {
    target.starts_with('/') && !target.split('/').any(|part| part == "..")
}

fn mount(
    source: &Source<'_, '_>,
    declared: &Declared<'_>,
    value: &Value,
    refusals: &mut Refusals,
) -> Option<PreviewPlanMount> {
    let (from, target, read_only, bind) = match value {
        Value::String(text) => {
            let parts = text.split(':').collect::<Vec<_>>();
            match parts.as_slice() {
                [target] => (None, *target, false, false),
                [from, target] => (Some(*from), *target, false, from.starts_with(['.', '/', '~'])),
                [from, target, mode] => (
                    Some(*from),
                    *target,
                    mode.split(',').any(|flag| flag == "ro"),
                    from.starts_with(['.', '/', '~']),
                ),
                _ => return refusals.readable(None),
            }
        }
        Value::Object(map) => {
            let kind = map.get("type").and_then(Value::as_str);
            let from = map.get("source").and_then(Value::as_str);
            let target = refusals.readable(map.get("target").and_then(Value::as_str))?;
            let read_only = map.get("read_only").and_then(Value::as_bool) == Some(true);
            match kind {
                Some("bind") => (from, target, read_only, true),
                Some("volume") => (from, target, read_only, false),
                Some("tmpfs") => {
                    return inside_container(target).then(|| PreviewPlanMount {
                        source: PreviewPlanSource::Memory,
                        target: target.to_owned(),
                        read_only,
                    });
                }
                _ => return refusals.readable(None),
            }
        }
        _ => return refusals.readable(None),
    };
    let socket = |path: &str| CONTAINER_SOCKETS.iter().any(|socket| path.ends_with(socket));
    if from.is_some_and(socket) || socket(target) {
        refusals.add(Refusal::ContainerSocket);
        return None;
    }
    if !inside_container(target) {
        return refusals.readable(None);
    }
    let from = match from {
        None => PreviewPlanSource::Anonymous,
        Some(path) if bind => {
            let inside = within(source.directory, path).filter(|_| !path.starts_with('~'));
            let Some(inside) = inside else {
                refusals.add(Refusal::OutsideRepository);
                return None;
            };
            PreviewPlanSource::Repository(inside)
        }
        Some(volume) => {
            if !container_name(volume) {
                return refusals.readable(None);
            }
            if Declared::check(declared.volumes, volume, refusals).is_none() {
                refusals.add(Refusal::UnsupportedSetting("volumes".to_owned()));
            }
            PreviewPlanSource::Volume(volume.to_owned())
        }
    };
    Some(PreviewPlanMount { source: from, target: target.to_owned(), read_only })
}

fn mounts(
    source: &Source<'_, '_>,
    declared: &Declared<'_>,
    body: &Map<String, Value>,
    refusals: &mut Refusals,
) -> Vec<PreviewPlanMount> {
    let entries = body.get("volumes").and_then(Value::as_array).into_iter().flatten();
    let mut mounts = entries
        .take(MAX_PREVIEW_PLAN_ENTRIES)
        .filter_map(|value| mount(source, declared, value, refusals))
        .collect::<Vec<_>>();
    let memory = match body.get("tmpfs") {
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
        Some(Value::String(target)) => vec![target.as_str()],
        _ => Vec::new(),
    };
    mounts.extend(memory.into_iter().filter(|target| inside_container(target)).map(|target| {
        PreviewPlanMount {
            source: PreviewPlanSource::Memory,
            target: target.to_owned(),
            read_only: false,
        }
    }));
    mounts
}

fn networks(
    declared: &Declared<'_>,
    body: &Map<String, Value>,
    aliases: &mut Vec<String>,
    refusals: &mut Refusals,
) -> Vec<String> {
    let names: Vec<&str> = match body.get("networks") {
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
        Some(Value::Object(map)) => {
            for settings in map.values() {
                let listed = settings.get("aliases").and_then(Value::as_array);
                aliases.extend(
                    listed.into_iter().flatten().filter_map(Value::as_str).map(str::to_owned),
                );
            }
            map.keys().map(String::as_str).collect()
        }
        _ => Vec::new(),
    };
    for name in &names {
        Declared::check(declared.networks, name, refusals);
    }
    names.into_iter().map(str::to_owned).collect()
}

fn planned_service(
    source: &mut Source<'_, '_>,
    declared: &Declared<'_>,
    services: &Map<String, Value>,
    name: &str,
    body: &Value,
    (refusals, declared_as): (&mut Refusals, &mut BTreeMap<String, PreviewPlanFrontend>),
) -> Result<Option<PreviewPlanService>, PreviewRejection> {
    let mut body = body.clone();
    let interpolated = interpolate_body(&mut body, source);
    let Some(missing) = refusals.readable(interpolated) else { return Ok(None) };
    for variable in missing {
        refusals.add(Refusal::MissingVariable(variable));
    }
    let Some(body) = refusals.readable(body.as_object()) else { return Ok(None) };
    refuse_settings(body, refusals);
    let mut aliases = ["hostname", "container_name"]
        .into_iter()
        .filter_map(|key| body.get(key)?.as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let networks = networks(declared, body, &mut aliases, refusals);
    let named = container_name(name)
        && aliases.iter().all(|alias| container_name(alias))
        && networks.iter().all(|network| preview_recipe_name(network));
    let working_directory =
        body.get("working_dir").and_then(scalar).filter(|path| !path.is_empty());
    if !named || working_directory.as_deref().is_some_and(|path| !inside_container(path)) {
        refusals.add(Refusal::Unreadable);
    }
    let mut command = |key: &str| {
        let value = body.get(key).filter(|value| !value.is_null())?;
        refusals.readable(words(value))
    };
    let entrypoint = command("entrypoint");
    let command = command("command");
    let environment = environment(source, body, refusals)?;
    let (environment, open) = open_values(environment, refusals);
    let depends_on = dependencies(body, services, refusals);
    let healthcheck = healthcheck(body, refusals);
    let ports = ports(body, refusals);
    let mounts = mounts(source, declared, body, refusals);
    let memory_bytes = memory(body, refusals);
    let settings = PreviewPlanFrontend {
        environment: environment.clone(),
        ports: ports.clone(),
        unset: unset_variables(refusals)
            .into_iter()
            .chain(open.iter().flat_map(|(_, parts)| parts).filter_map(|part| match part {
                PreviewPlanPart::Variable(name) => Some(name.clone()),
                PreviewPlanPart::Text(_) => None,
            }))
            .collect(),
    };
    declared_as.insert(name.to_owned(), settings);
    Ok(image(source, name, body, refusals)?.map(|Planned { image, build }| PreviewPlanService {
        name: name.to_owned(),
        aliases,
        image,
        build,
        entrypoint,
        command,
        environment,
        open,
        working_directory,
        user: body.get("user").and_then(scalar),
        depends_on,
        healthcheck,
        ports,
        mounts,
        networks,
        memory_bytes,
    }))
}

fn published_ports(service: &PreviewPlanService) -> usize {
    service.ports.iter().filter(|port| port.published.is_some()).count()
}

fn start_order(
    mut pending: BTreeMap<String, PreviewPlanService>,
    refused: &mut Vec<(String, Vec<Refusal>)>,
    limits: PreviewServiceLimits,
) -> Vec<PreviewPlanService> {
    let mut started: Vec<PreviewPlanService> = Vec::new();
    let mut memory = 0u64;
    loop {
        let runs = |name: &str| started.iter().any(|service| service.name == name);
        let ready = pending
            .values()
            .find(|service| service.depends_on.iter().all(|dependency| runs(&dependency.service)));
        let (name, refusal) = match ready {
            Some(service) => (service.name.clone(), None),
            None => {
                let broken = pending.values().find(|service| {
                    service.depends_on.iter().any(|dependency| {
                        !runs(&dependency.service) && !pending.contains_key(&dependency.service)
                    })
                });
                match broken {
                    Some(service) => (service.name.clone(), Some(Refusal::DependencyUnavailable)),
                    None => break,
                }
            }
        };
        let Some(service) = pending.remove(&name) else { break };
        let total = service.memory_bytes.map_or(Some(memory), |bytes| memory.checked_add(bytes));
        let published = started.iter().chain([&service]).map(published_ports).sum::<usize>();
        let fits = |total: &u64| {
            *total <= limits.services_memory_bytes && published <= MAX_PREVIEW_PUBLISHED_PORTS
        };
        match (refusal, total.filter(fits)) {
            (Some(refusal), _) => refused.push((name, vec![refusal])),
            (None, None) => refused.push((name, vec![Refusal::OverLimit])),
            (None, Some(total)) => {
                memory = total;
                started.push(service);
            }
        }
    }
    refused.extend(pending.into_keys().map(|name| (name, vec![Refusal::DependencyCycle])));
    started
}

pub fn service_plan(
    reader: &RevisionBlobReader<'_>,
    directory: &str,
    text: &str,
    (inputs, scripted): (&ServiceInputs, bool),
) -> Result<Option<ServicePlanning>, PreviewRejection> {
    let Some(document) = compose_document(text) else { return Ok(None) };
    let Some(services) = document.get("services").and_then(Value::as_object) else {
        return Ok(None);
    };
    let mut source = Source {
        reader,
        directory,
        variables: BTreeMap::new(),
        filled: inputs.values.clone(),
        files: Vec::new(),
        scripted,
    };
    if let Some(text) = source.tracked_file(&join(directory, DOTENV))? {
        source.variables.extend(assignments(&text));
        source.filled.extend(assignments(&text));
    }
    let declared = Declared {
        volumes: document.get("volumes").and_then(Value::as_object),
        networks: document.get("networks").and_then(Value::as_object),
    };
    let included = document.get("include").is_some_and(|include| !is_unset(include));
    let mut pending = BTreeMap::new();
    let mut refused = Vec::new();
    let mut settings = BTreeMap::new();
    for (name, body) in services {
        let mut refusals = Refusals::default();
        if included {
            refusals.add(Refusal::Include);
        }
        let outcome = (&mut refusals, &mut settings);
        let body = inferred_build(&mut source, &inputs.builds, body)?;
        let service = planned_service(&mut source, &declared, services, name, &body, outcome)?;
        match service {
            Some(service) if refusals.0.is_empty() => {
                pending.insert(name.clone(), service);
            }
            _ => refused.push((name.clone(), refusals.0)),
        }
    }
    let host = host_total_memory_bytes().map_err(|_| PreviewRejection::InvalidConfiguration)?;
    let limits = PreviewServiceLimits::for_host_memory(host);
    let services = start_order(pending, &mut refused, limits);
    Ok(Some(ServicePlanning {
        plan: PreviewServicePlan { services, refused, limits },
        files: source.files,
        declared: settings,
    }))
}
