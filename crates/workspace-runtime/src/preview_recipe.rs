use std::collections::{BTreeMap, BTreeSet};

use git_engine::RevisionBlobReader;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use shared_errors::{CodeIndexSkip, Error};
use shared_types::preview::{
    MAX_PREVIEW_CONFIG_BYTES, PreviewCommand, PreviewProposal, PreviewRejection,
    validate_preview_path,
};
use shared_types::preview_recipe::{
    MAX_PREVIEW_RECIPE_FILES, MAX_PREVIEW_SERVICE_VALUES, MAX_PREVIEW_SERVICES, PreviewRecipe,
    PreviewRecipeFile, PreviewRecipeService, PreviewRecipeSource, preview_recipe_name,
};

use crate::bounded_yaml::{YamlLimits, bounded_options};
use crate::preview_image_source::{
    ImageBuild, build_lines, chosen_builds, compose_name, frontend_line, image_repository,
    preferred_compose, project_files,
};
use crate::preview_services::{self, ServiceInputs};
use crate::preview_setup::PreviewSetupChoices;
use crate::preview_start_script::{chosen_script, start_scripts};

const HELD_VALUE: &str = "held";
const DEVCONTAINER_DIRECTORY: &str = ".devcontainer";
const DEVCONTAINER_NAME: &str = "devcontainer.json";
const DEVCONTAINER_ROOT_NAME: &str = ".devcontainer.json";
const DEVCONTAINER_SERVICE: &str = "devcontainer";
const FLAKE_NAME: &str = "flake.nix";
pub(crate) const RECIPE_MARKERS: [&str; 7] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
    DEVCONTAINER_NAME,
    DEVCONTAINER_ROOT_NAME,
    FLAKE_NAME,
];
const PROJECT_FILES: [&str; 3] = ["package.json", "manage.py", "pyproject.toml"];
const FRONTEND_NAMES: [&str; 6] = ["web", "frontend", "front", "ui", "client", "app"];
const BACKEND_NAMES: [&str; 4] = ["api", "backend", "server", "worker"];
const SHELL_CHARACTERS: &str = "&|;<>$`()";
const FLAKE_OUTPUTS: [&str; 2] = ["devShells", "apps"];
const SYSTEM_SUFFIXES: [&str; 2] = ["-linux", "-darwin"];
const INTERPOLATION: &str = "$";
const YAML_DEPTH: usize = 16;
const DEFAULT_DOCKERFILE: &str = "Dockerfile";
const YAML_EVENTS: usize = 8192;
const YAML_NODES: usize = 4096;
const YAML_ANCHORS: usize = 32;
const YAML_ALIASES: usize = 64;

struct Found {
    owner: String,
    recipe: PreviewRecipe,
    workspace_service: Option<String>,
    setup: Option<PreviewCommand>,
}

#[derive(Default)]
pub(crate) struct Recipes(Vec<Found>);

struct Parsed {
    services: Vec<PreviewRecipeService>,
    entries: Vec<String>,
    workspace_service: Option<String>,
    setup: Option<PreviewCommand>,
    referenced: Vec<PreviewRecipeFile>,
    start_script: Option<String>,
}

pub(crate) fn join(directory: &str, name: &str) -> String {
    if directory == "." { name.to_owned() } else { format!("{directory}/{name}") }
}

pub(crate) fn parent(directory: &str) -> &str {
    directory.rsplit_once('/').map_or(".", |(parent, _)| parent)
}

pub(crate) fn within(directory: &str, relative: &str) -> Option<String> {
    if relative.starts_with('/') {
        return None;
    }
    let mut parts = directory.split('/').filter(|part| *part != ".").collect::<Vec<_>>();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(if parts.is_empty() { ".".to_owned() } else { parts.join("/") })
}

pub(crate) fn fingerprint(path: &str, text: &str) -> PreviewRecipeFile {
    PreviewRecipeFile {
        path: path.to_owned(),
        sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
    }
}

pub(crate) fn read(
    reader: &RevisionBlobReader<'_>,
    path: &str,
) -> Result<Option<String>, PreviewRejection> {
    match reader.read_blob_text_bounded(path, MAX_PREVIEW_CONFIG_BYTES) {
        Ok(text) => Ok(text.filter(|text| !text.contains(char::REPLACEMENT_CHARACTER))),
        Err(Error::CodeIndexSkipped { reason: CodeIndexSkip::Oversize { .. } }) => Ok(None),
        Err(_) => Err(PreviewRejection::InvalidConfiguration),
    }
}

fn bounded<T>(values: impl IntoIterator<Item = Option<T>>) -> Option<Vec<T>> {
    let mut collected = Vec::new();
    for value in values {
        if collected.len() >= MAX_PREVIEW_SERVICE_VALUES {
            return None;
        }
        collected.push(value?);
    }
    Some(collected)
}

fn name(value: &str) -> Option<String> {
    preview_recipe_name(value).then(|| value.to_owned())
}

fn variable_names(value: Option<&Value>) -> Option<Vec<String>> {
    match value {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Object(map)) => bounded(map.keys().map(|key| name(key))),
        Some(Value::Array(list)) => bounded(list.iter().map(|entry| {
            let entry = entry.as_str()?;
            name(entry.split_once('=').map_or(entry, |(key, _)| key))
        })),
        Some(_) => None,
    }
}

pub(crate) fn container_port(value: &Value) -> Option<u16> {
    let port = match value {
        Value::Number(number) => u16::try_from(number.as_u64()?).ok(),
        Value::String(text) => {
            let text = text.split_once('/').map_or(text.as_str(), |(port, _)| port);
            text.rsplit(':').next()?.parse().ok()
        }
        Value::Object(map) => return container_port(map.get("target")?),
        _ => None,
    };
    port.filter(|port| *port != 0)
}

fn ports(values: &[Option<&Value>]) -> Option<Vec<u16>> {
    let mut ports = BTreeSet::new();
    for value in values.iter().flatten() {
        ports.extend(value.as_array()?.iter().filter_map(container_port));
    }
    (ports.len() <= MAX_PREVIEW_SERVICE_VALUES).then(|| ports.into_iter().collect())
}

fn volume_target(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            text.rsplit(':').find(|part| part.starts_with('/')).map(str::to_owned)
        }
        Value::Object(map) => map.get("target")?.as_str().map(str::to_owned),
        _ => None,
    }
}

fn build_root(directory: &str, build: Option<&Value>) -> Option<Option<String>> {
    let context = match build {
        None | Some(Value::Null) => return Some(None),
        Some(Value::String(context)) => context.as_str(),
        Some(Value::Object(map)) => match map.get("context") {
            None => ".",
            Some(context) => context.as_str()?,
        },
        Some(_) => return None,
    };
    if context.contains("://") || context.starts_with("git@") {
        return Some(None);
    }
    within(directory, context).map(Some)
}

pub(crate) fn compose_dockerfiles(directory: &str, text: &str) -> Vec<(String, String)> {
    let document = compose_document(text);
    let services = document.as_ref().and_then(|document| document.get("services")?.as_object());
    services
        .into_iter()
        .flat_map(Map::values)
        .filter_map(|body| {
            let build = body.get("build")?;
            let context = build_root(directory, Some(build))??;
            let dockerfile = match build.get("dockerfile") {
                Some(dockerfile) => dockerfile.as_str()?,
                None => DEFAULT_DOCKERFILE,
            };
            let path = within(&context, dockerfile)?;
            Some((context, path))
        })
        .collect()
}

fn compose_service(directory: &str, key: &str, body: &Value) -> Option<PreviewRecipeService> {
    let body = body.as_object()?;
    let depends_on = match body.get("depends_on") {
        None => Vec::new(),
        Some(Value::Object(map)) => bounded(map.keys().map(|key| name(key)))?,
        Some(Value::Array(list)) => bounded(list.iter().map(|entry| name(entry.as_str()?)))?,
        Some(_) => return None,
    };
    let volumes = match body.get("volumes") {
        None => Vec::new(),
        Some(list) => bounded(list.as_array()?.iter().map(volume_target))?,
    };
    let healthcheck = body
        .get("healthcheck")
        .is_some_and(|check| check.get("disable").and_then(Value::as_bool) != Some(true));
    Some(PreviewRecipeService {
        name: name(key)?,
        frontend: false,
        image: match body.get("image") {
            None => None,
            Some(image) => Some(image.as_str()?.to_owned()),
        },
        build: build_root(directory, body.get("build"))?,
        ports: ports(&[body.get("ports"), body.get("expose")])?,
        environment: variable_names(body.get("environment"))?,
        depends_on,
        healthcheck,
        volumes,
        refusals: Vec::new(),
    })
}

pub(crate) fn compose_document(text: &str) -> Option<Value> {
    let limits = YamlLimits {
        bytes: MAX_PREVIEW_CONFIG_BYTES,
        depth: YAML_DEPTH,
        events: YAML_EVENTS,
        nodes: YAML_NODES,
        anchors: YAML_ANCHORS,
        aliases: YAML_ALIASES,
    };
    serde_saphyr::from_str_with_options(text, bounded_options(limits)).ok()
}

fn compose_services(directory: &str, document: &Value) -> Option<Vec<PreviewRecipeService>> {
    let services = document.get("services")?.as_object()?;
    if services.len() > MAX_PREVIEW_SERVICES {
        return None;
    }
    let mut services = services
        .iter()
        .map(|(key, body)| compose_service(directory, key, body))
        .collect::<Option<Vec<_>>>()?;
    services.sort_by(|left, right| left.name.cmp(&right.name));
    Some(services)
}

fn planned_compose(
    reader: &RevisionBlobReader<'_>,
    path: &str,
    text: &str,
    (referenced, chosen): (&mut Vec<PreviewRecipeFile>, &mut Option<String>),
    inputs: &ServiceInputs,
) -> Result<Option<Vec<PreviewRecipeService>>, PreviewRejection> {
    let directory = parent(path);
    let Some(document) = compose_document(text) else { return Ok(None) };
    let Some(mut services) = compose_services(directory, &document) else { return Ok(None) };
    let script = match chosen {
        Some(_) => None,
        None => chosen_script(start_scripts(reader, path)?, inputs.script.as_deref()),
    };
    let scripted = chosen.is_some() || script.is_some();
    let planned = preview_services::service_plan(reader, directory, text, (inputs, scripted))?;
    let Some(planned) = planned else { return Ok(None) };
    if let Some(script) = script {
        *chosen = Some(script.path.clone());
        referenced.push(script);
    }
    for service in services.iter_mut().filter(|service| service.build.is_none()) {
        let image = service.image.as_deref().map(image_repository);
        service.build =
            image.and_then(|image| inputs.builds.get(image)).map(|found| found.context.clone());
    }
    for (name, refusals) in planned.plan.refused {
        if let Some(service) = services.iter_mut().find(|service| service.name == name) {
            service.refusals = refusals;
        }
    }
    for file in planned.files {
        if !referenced.contains(&file) {
            referenced.push(file);
        }
    }
    Ok(Some(services))
}

fn setup_command(value: Option<&Value>) -> Option<PreviewCommand> {
    let command = match value? {
        Value::String(line) => PreviewCommand::parse_line(line).ok()?,
        Value::Array(words) => {
            let mut words = words.iter().map(|word| word.as_str().map(str::to_owned));
            PreviewCommand { executable: words.next()??, args: words.collect::<Option<Vec<_>>>()? }
        }
        _ => return None,
    };
    let plain = !command
        .args
        .iter()
        .any(|word| word.contains(|character: char| SHELL_CHARACTERS.contains(character)));
    (plain && command.validate().is_ok()).then_some(command)
}

fn own_container(directory: &str, document: &Map<String, Value>) -> Option<PreviewRecipeService> {
    let build = document.get("build");
    let mut environment = BTreeSet::new();
    environment.extend(variable_names(document.get("containerEnv"))?);
    environment.extend(variable_names(document.get("remoteEnv"))?);
    Some(PreviewRecipeService {
        name: DEVCONTAINER_SERVICE.to_owned(),
        frontend: false,
        image: match document.get("image") {
            None => None,
            Some(image) => Some(image.as_str()?.to_owned()),
        },
        build: build_root(directory, build)?,
        environment: environment.into_iter().collect(),
        ..PreviewRecipeService::default()
    })
}

fn devcontainer(
    reader: &RevisionBlobReader<'_>,
    directory: &str,
    text: &str,
    inputs: &ServiceInputs,
) -> Result<Option<Parsed>, PreviewRejection> {
    let Ok(Value::Object(document)) = review_analysis::jsonc::<Value>(text) else {
        return Ok(None);
    };
    let composes = match document.get("dockerComposeFile") {
        None => Vec::new(),
        Some(Value::String(file)) => vec![file.as_str()],
        Some(Value::Array(files)) => match bounded(files.iter().map(Value::as_str)) {
            Some(files) => files,
            None => return Ok(None),
        },
        Some(_) => return Ok(None),
    };
    if 1 + composes.len() + PROJECT_FILES.len() > MAX_PREVIEW_RECIPE_FILES {
        return Ok(None);
    }
    let mut services: Vec<PreviewRecipeService> = Vec::new();
    let mut referenced = Vec::new();
    let mut start_script = None;
    for file in &composes {
        let path = within(directory, file)
            .filter(|path| path != "." && validate_preview_path(path).is_ok());
        let Some(path) = path else { return Ok(None) };
        let Some(text) = read(reader, &path)? else { return Ok(None) };
        let chosen = (&mut referenced, &mut start_script);
        let found = planned_compose(reader, &path, &text, chosen, inputs)?;
        let Some(found) = found else { return Ok(None) };
        for service in found {
            if !services.iter().any(|held| held.name == service.name) {
                services.push(service);
            }
        }
        referenced.push(fingerprint(&path, &text));
    }
    let workspace_service = if composes.is_empty() {
        let Some(service) = own_container(directory, &document) else { return Ok(None) };
        services.push(service);
        Some(DEVCONTAINER_SERVICE.to_owned())
    } else {
        document.get("service").and_then(Value::as_str).and_then(name)
    };
    let Some(forwarded) = ports(&[document.get("forwardPorts")]) else { return Ok(None) };
    if let Some(service) =
        services.iter_mut().find(|service| Some(&service.name) == workspace_service.as_ref())
    {
        let merged = service.ports.iter().copied().chain(forwarded).collect::<BTreeSet<_>>();
        service.ports = merged.into_iter().collect();
    }
    Ok(Some(Parsed {
        services,
        entries: Vec::new(),
        workspace_service,
        setup: setup_command(document.get("postCreateCommand")),
        referenced,
        start_script,
    }))
}

fn nix_tokens(text: &str) -> Vec<&str> {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || b"_-'".contains(&byte);
    let bytes = text.as_bytes();
    let find = |from: usize, end: &str| {
        text.get(from..).and_then(|rest| rest.find(end)).map_or(bytes.len(), |at| from + at)
    };
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let next = bytes.get(index + 1);
        match bytes[index] {
            b'#' => index = find(index, "\n"),
            b'/' if next == Some(&b'*') => index = find(index + 2, "*/") + 2,
            b'\'' if next == Some(&b'\'') => index = find(index + 2, "''") + 2,
            b'"' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'"' {
                    index += if bytes[index] == b'\\' { 2 } else { 1 };
                }
                index += 1;
            }
            b'$' if next == Some(&b'{') => {
                index = find(index, "}") + 1;
                tokens.push(INTERPOLATION);
            }
            byte if word(byte) => {
                let start = index;
                while index < bytes.len() && word(bytes[index]) {
                    index += 1;
                }
                tokens.extend(text.get(start..index));
            }
            byte => {
                if !byte.is_ascii_whitespace() {
                    tokens.extend(text.get(index..index + 1));
                }
                index += 1;
            }
        }
    }
    tokens
}

fn closing_brace(tokens: &[&str], open: usize) -> usize {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match *token {
            "{" => depth += 1,
            "}" if depth <= 1 => return index,
            "}" => depth -= 1,
            _ => {}
        }
    }
    tokens.len()
}

fn block_names<'text>(tokens: &[&'text str], from: usize) -> Vec<&'text str> {
    let mut open = from;
    loop {
        let Some(found) = tokens.iter().skip(open).position(|token| *token == "{") else {
            return Vec::new();
        };
        open += found;
        let close = closing_brace(tokens, open);
        if tokens.get(close + 1) != Some(&":") {
            break;
        }
        open = close + 1;
    }
    let mut names = Vec::new();
    let mut depth = 0usize;
    for index in open..closing_brace(tokens, open) {
        match tokens[index] {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            token
                if depth == 1
                    && matches!(tokens.get(index - 1), Some(&"{" | &";"))
                    && tokens.get(index + 1) == Some(&"=") =>
            {
                names.push(token);
            }
            _ => {}
        }
    }
    names
}

fn flake_entries(text: &str) -> Vec<String> {
    let tokens = nix_tokens(text);
    let system = |name: &str| SYSTEM_SUFFIXES.iter().any(|suffix| name.ends_with(suffix));
    let mut entries = BTreeSet::new();
    let outputs = tokens.iter().enumerate().filter(|(_, token)| FLAKE_OUTPUTS.contains(*token));
    for (start, output) in outputs.take(MAX_PREVIEW_SERVICE_VALUES) {
        let mut index = start + 1;
        let mut last = None;
        while tokens.get(index) == Some(&".") {
            last = tokens
                .get(index + 1)
                .copied()
                .filter(|part| *part != INTERPOLATION && !system(part));
            index += 2;
        }
        if tokens.get(index) != Some(&"=") {
            continue;
        }
        let names = match last {
            Some(last) => vec![last],
            None => block_names(&tokens, index + 1),
        };
        entries.extend(
            names
                .into_iter()
                .filter(|name| !system(name))
                .map(|name| format!("{output}.{name}"))
                .filter(|entry| preview_recipe_name(entry)),
        );
    }
    entries.into_iter().take(MAX_PREVIEW_SERVICE_VALUES).collect()
}

fn candidates(
    roots: &BTreeMap<String, BTreeSet<String>>,
    chosen: Option<&String>,
) -> Vec<(PreviewRecipeSource, String, String)> {
    let mut candidates = Vec::new();
    for (directory, names) in roots {
        let last = directory.rsplit('/').next();
        let contained = last == Some(DEVCONTAINER_DIRECTORY);
        if !contained
            && chosen.is_none()
            && let Some(file) = preferred_compose(names)
        {
            let path = join(directory, file);
            candidates.push((PreviewRecipeSource::Compose, directory.clone(), path));
        }
        let devcontainer = [
            (contained, DEVCONTAINER_NAME, parent(directory)),
            (!contained, DEVCONTAINER_ROOT_NAME, directory.as_str()),
        ];
        for (applies, file, owner) in devcontainer {
            if applies && names.contains(file) {
                let path = join(directory, file);
                candidates.push((PreviewRecipeSource::DevContainer, owner.to_owned(), path));
            }
        }
        if names.contains(FLAKE_NAME) {
            let path = join(directory, FLAKE_NAME);
            candidates.push((PreviewRecipeSource::Flake, directory.clone(), path));
        }
    }
    if let Some(path) = chosen {
        let directory = parent(path);
        let listed = roots.get(directory).is_some_and(|names| {
            names.iter().any(|name| join(directory, name) == *path && compose_name(name).is_some())
        });
        if listed {
            candidates.push((PreviewRecipeSource::Compose, directory.to_owned(), path.clone()));
        }
    }
    candidates.sort_by_key(|(source, _, path)| {
        (path.matches('/').count(), *source == PreviewRecipeSource::DevContainer, path.clone())
    });
    candidates.truncate(MAX_PREVIEW_RECIPE_FILES);
    candidates
}

fn parse(
    reader: &RevisionBlobReader<'_>,
    source: PreviewRecipeSource,
    path: &str,
    text: &str,
    inputs: &ServiceInputs,
) -> Result<Option<Parsed>, PreviewRejection> {
    let directory = parent(path);
    let empty = Parsed {
        services: Vec::new(),
        entries: Vec::new(),
        workspace_service: None,
        setup: None,
        referenced: Vec::new(),
        start_script: None,
    };
    Ok(match source {
        PreviewRecipeSource::Compose => {
            let mut referenced = Vec::new();
            let mut start_script = None;
            let chosen = (&mut referenced, &mut start_script);
            planned_compose(reader, path, text, chosen, inputs)?.map(|services| Parsed {
                services,
                referenced,
                start_script,
                ..empty
            })
        }
        PreviewRecipeSource::DevContainer => devcontainer(reader, directory, text, inputs)?,
        PreviewRecipeSource::Flake => Some(Parsed { entries: flake_entries(text), ..empty }),
        PreviewRecipeSource::ProjectFiles => None,
    })
}

fn found(
    reader: &RevisionBlobReader<'_>,
    source: PreviewRecipeSource,
    owner: String,
    (path, inputs): (String, &ServiceInputs),
) -> Result<Found, PreviewRejection> {
    let text = read(reader, &path)?;
    let parsed = match &text {
        Some(text) => parse(reader, source, &path, text, inputs)?,
        None => None,
    };
    let mut recipe = PreviewRecipe {
        source,
        files: text.iter().map(|text| fingerprint(&path, text)).collect(),
        services: Vec::new(),
        entries: Vec::new(),
        unreadable: Vec::new(),
        start_script: None,
    };
    let mut found = Found { owner, recipe: recipe.clone(), workspace_service: None, setup: None };
    if let Some(parsed) = parsed {
        recipe.files.extend(parsed.referenced);
        recipe.services = parsed.services;
        recipe.entries = parsed.entries;
        recipe.start_script = parsed.start_script;
        if recipe.is_valid() {
            found.recipe = recipe;
            found.workspace_service = parsed.workspace_service;
            found.setup = parsed.setup;
            return Ok(found);
        }
    }
    found.recipe.unreadable.push(path);
    Ok(found)
}

fn named(service: &PreviewRecipeService, root: &str, names: &[&str]) -> bool {
    let directory = root.rsplit('/').next();
    names.iter().any(|name| service.name == *name || directory == Some(*name))
}

fn beside(found: &Found, root: &str) -> bool {
    found.recipe.source == PreviewRecipeSource::Compose
        && found.owner != "."
        && covers(parent(&found.owner), root)
}

fn bare_container(found: &Found) -> bool {
    found.recipe.source == PreviewRecipeSource::DevContainer
        && found.recipe.services.iter().all(|service| service.name == DEVCONTAINER_SERVICE)
}

pub(crate) fn inferred_builds(
    reader: &RevisionBlobReader<'_>,
    dockerfiles: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, ImageBuild>, PreviewRejection> {
    let lines = build_lines(reader, &project_files(reader)?)?;
    Ok(chosen_builds(&lines, dockerfiles))
}

fn covers(owner: &str, root: &str) -> bool {
    owner == "."
        || root.strip_prefix(owner).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl Recipes {
    pub(crate) fn read(
        reader: &RevisionBlobReader<'_>,
        roots: &BTreeMap<String, BTreeSet<String>>,
        choices: &PreviewSetupChoices,
    ) -> Result<Self, PreviewRejection> {
        let candidates = candidates(roots, choices.compose_file.as_ref());
        let composed = candidates.iter().any(|(source, ..)| {
            matches!(source, PreviewRecipeSource::Compose | PreviewRecipeSource::DevContainer)
        });
        let builds = match composed {
            true => inferred_builds(reader, &choices.dockerfiles)?,
            false => BTreeMap::new(),
        };
        let values =
            choices.held.iter().map(|name| (name.clone(), HELD_VALUE.to_owned())).collect();
        let script = choices.start_script.clone();
        let inputs = ServiceInputs { builds, values, script };
        candidates
            .into_iter()
            .map(|(source, owner, path)| found(reader, source, owner, (path, &inputs)))
            .collect::<Result<_, _>>()
            .map(Self)
    }

    fn building<'held>(
        &'held self,
        root: &'held str,
    ) -> impl Iterator<Item = &'held PreviewRecipeService> {
        self.0
            .iter()
            .flat_map(|found| &found.recipe.services)
            .filter(move |service| service.build.as_deref() == Some(root))
    }

    pub(crate) fn rank(&self, root: &str) -> (bool, bool, bool) {
        let mut rank = (false, false, false);
        for service in self.building(root) {
            rank.0 |= named(service, root, &BACKEND_NAMES);
            rank.1 |= named(service, root, &FRONTEND_NAMES);
            rank.2 = true;
        }
        rank
    }

    fn applicable(&self, root: &str) -> Option<&Found> {
        let builds = |found: &Found| {
            found.recipe.services.iter().any(|service| service.build.as_deref() == Some(root))
        };
        self.0
            .iter()
            .filter(|found| builds(found) || covers(&found.owner, root) || beside(found, root))
            .min_by_key(|found| {
                (
                    !found.recipe.unreadable.is_empty(),
                    found.recipe.source == PreviewRecipeSource::Flake,
                    bare_container(found),
                    !builds(found),
                    !covers(&found.owner, root),
                    std::cmp::Reverse(found.owner.len()),
                )
            })
    }

    pub(crate) fn apply(
        &self,
        reader: &RevisionBlobReader<'_>,
        mut proposal: PreviewProposal,
    ) -> Result<PreviewProposal, PreviewRejection> {
        let root = proposal.project_root.clone();
        let Some(found) = self.applicable(&root) else { return Ok(proposal) };
        let mut recipe = found.recipe.clone();
        let readable = recipe.unreadable.is_empty();
        if !readable {
            recipe.source = PreviewRecipeSource::ProjectFiles;
        }
        for other in self.0.iter().filter(|other| covers(&other.owner, &root)) {
            for path in &other.recipe.unreadable {
                if !recipe.unreadable.contains(path) {
                    recipe.unreadable.push(path.clone());
                }
            }
        }
        let built = recipe.services.iter().any(|service| service.build.as_ref() == Some(&root));
        for service in &mut recipe.services {
            service.frontend = if built {
                service.build.as_ref() == Some(&root)
            } else {
                match &found.workspace_service {
                    Some(workspace) => service.name == *workspace,
                    None => FRONTEND_NAMES.contains(&service.name.as_str()),
                }
            };
        }
        for file in PROJECT_FILES {
            let path = join(&root, file);
            if let Some(text) = read(reader, &path)? {
                recipe.files.push(fingerprint(&path, &text));
            } else if reader
                .path_entry_exists(&path)
                .map_err(|_| PreviewRejection::InvalidConfiguration)?
            {
                recipe.unreadable.push(path);
            }
        }
        if recipe.source == PreviewRecipeSource::Compose
            && let Some(line) = frontend_line(reader, &root)?
        {
            let file = fingerprint(&line.path, &line.text);
            if !recipe.files.contains(&file) {
                recipe.files.push(file);
            }
        }
        if let Some(setup) = &found.setup
            && setup.executable == proposal.install.executable
        {
            proposal.install = setup.clone();
        }
        proposal.recipe = Some(recipe);
        proposal.validate()?;
        Ok(proposal)
    }
}
