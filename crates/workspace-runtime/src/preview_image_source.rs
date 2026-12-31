use std::collections::{BTreeMap, BTreeSet};

use git_engine::{RevisionBlobReader, RevisionTreeListingTruncation};
use serde::Serialize;
use shared_types::preview::PreviewRejection;

use crate::preview_recipe::{parent, read, within};

const PROJECT_FILE_LIMIT: usize = 2048;
const MAX_BUILD_SOURCES: usize = 64;
const BUILDERS: [&str; 2] = ["docker", "podman"];
const BUILD_WORD: &str = "build";
const SHELL_BREAKS: [&str; 4] = ["&&", "||", ";", "|"];
const CI_FILES: [&str; 4] =
    [".gitlab-ci.yml", ".woodpecker.yml", ".woodpecker.yaml", "bitbucket-pipelines.yml"];
const CI_DIRECTORIES: [&str; 2] = [".github/workflows", ".woodpecker"];
const YAML_SUFFIXES: [&str; 2] = [".yml", ".yaml"];
const COMPOSE_STEMS: [&str; 2] = ["docker-compose", "compose"];
const LOCAL_WORDS: [&str; 3] = ["local", "dev", "development"];
const SHARED_WORDS: [&str; 5] = ["prod", "production", "ci", "test", "e2e"];
const FRONTEND_MANIFEST: &str = "Makefile";
const PACKAGE_MANAGERS: [&str; 3] = ["npm", "pnpm", "yarn"];
const DEV_SCRIPT: &str = "dev";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBuild {
    pub dockerfile: String,
    pub context: String,
    pub target: Option<String>,
    pub args: Vec<(String, String)>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposeName {
    Exact,
    Local,
    Other,
    Shared,
}

pub(crate) fn compose_name(name: &str) -> Option<ComposeName> {
    let stem = YAML_SUFFIXES.iter().find_map(|suffix| name.strip_suffix(suffix))?;
    let rest = COMPOSE_STEMS.iter().find_map(|prefix| stem.strip_prefix(prefix))?;
    if rest.is_empty() {
        return Some(ComposeName::Exact);
    }
    let words = rest.strip_prefix(['.', '-', '_'])?.split(['.', '-', '_']).collect::<Vec<_>>();
    let named = |known: &[&str]| words.iter().any(|word| known.contains(word));
    Some(match (named(&SHARED_WORDS), named(&LOCAL_WORDS)) {
        (true, _) => ComposeName::Shared,
        (false, true) => ComposeName::Local,
        (false, false) => ComposeName::Other,
    })
}

pub(crate) fn preferred_compose(names: &BTreeSet<String>) -> Option<&String> {
    let ranked = |wanted: ComposeName| {
        names.iter().filter(move |name| compose_name(name) == Some(wanted)).collect::<Vec<_>>()
    };
    if let Some(exact) = ranked(ComposeName::Exact).first().copied() {
        return Some(exact);
    }
    for wanted in [ComposeName::Local, ComposeName::Other] {
        match ranked(wanted).as_slice() {
            [] => {}
            [only] => return Some(*only),
            _ => return None,
        }
    }
    None
}

pub(crate) fn ci_file(path: &str) -> bool {
    CI_FILES.contains(&path)
        || CI_DIRECTORIES
            .iter()
            .any(|directory| path.strip_prefix(directory).is_some_and(|rest| rest.starts_with('/')))
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn dockerfile_name(name: &str) -> bool {
    name.starts_with("Dockerfile") || name.ends_with(".Dockerfile")
}

fn build_script(name: &str) -> bool {
    name == FRONTEND_MANIFEST || name.ends_with(".mk") || name.ends_with(".sh")
}

#[derive(Debug, Default)]
pub(crate) struct ProjectFiles {
    pub compose: Vec<String>,
    pub dockerfiles: Vec<String>,
    sources: Vec<String>,
}

pub(crate) fn project_files(
    reader: &RevisionBlobReader<'_>,
) -> Result<ProjectFiles, PreviewRejection> {
    let invalid = |_| PreviewRejection::InvalidConfiguration;
    let wanted = |name: &str| {
        compose_name(name).is_some()
            || dockerfile_name(name)
            || build_script(name)
            || YAML_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
    };
    let listing = reader.list_blob_paths_matching(&wanted, PROJECT_FILE_LIMIT).map_err(invalid)?;
    if listing.truncation == RevisionTreeListingTruncation::MatchesBudgetExceeded {
        return Err(PreviewRejection::ConfigurationTooLarge);
    }
    let mut files = ProjectFiles::default();
    for path in listing.paths {
        let name = file_name(&path);
        if compose_name(name).is_some() {
            files.compose.push(path);
        } else if dockerfile_name(name) {
            files.dockerfiles.push(path);
        } else if build_script(name) || ci_file(&path) {
            files.sources.push(path);
        }
    }
    files.sources.sort_by_key(|path| (ci_file(path), path.matches('/').count()));
    Ok(files)
}

fn logical_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut pending = String::new();
    for line in text.lines() {
        let line = line.trim();
        if pending.is_empty() && line.starts_with('#') {
            continue;
        }
        match line.strip_suffix('\\') {
            Some(continued) => pending.push_str(continued),
            None => {
                pending.push_str(line);
                lines.push(std::mem::take(&mut pending));
            }
        }
    }
    lines
}

fn words(line: &str) -> Vec<&str> {
    line.split_whitespace().map(|word| word.trim_matches(['"', '\''])).collect()
}

fn without_leading_variable(value: &str) -> &str {
    match value.split_once('/') {
        Some((first, rest)) if first.starts_with('$') => rest,
        _ => value,
    }
}

pub(crate) fn image_repository(reference: &str) -> &str {
    let reference = without_leading_variable(reference);
    let name_start = match reference.rfind('/') {
        Some(at) => at + 1,
        None => 0,
    };
    match reference[name_start..].find([':', '@', '$']) {
        Some(at) => &reference[..name_start + at],
        None => reference,
    }
}

pub(crate) fn without_registry(repository: &str) -> bool {
    match repository.split_once('/') {
        Some((host, _)) => !host.contains(['.', ':']) && host != "localhost",
        None => true,
    }
}

#[derive(Default)]
struct BuildLine<'a> {
    dockerfile: Option<&'a str>,
    tags: Vec<&'a str>,
    target: Option<&'a str>,
    args: Vec<(String, String)>,
    context: Option<&'a str>,
}

fn build_line<'a>(words: &[&'a str]) -> Option<BuildLine<'a>> {
    let start = words.iter().enumerate().position(|(index, word)| {
        *word == BUILD_WORD
            && words[..index].iter().rev().take(2).any(|word| {
                BUILDERS.iter().any(|builder| word.trim_start_matches(['@', '-']) == *builder)
            })
    })?;
    let mut found = BuildLine::default();
    let mut rest = words.iter().skip(start + 1).copied();
    while let Some(word) = rest.next() {
        if SHELL_BREAKS.contains(&word) {
            break;
        }
        let (flag, attached) = match word.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
            _ => (word, None),
        };
        let mut value = || attached.or_else(|| rest.next());
        match flag {
            "-f" | "--file" => found.dockerfile = value(),
            "-t" | "--tag" => found.tags.extend(value()),
            "--target" => found.target = value(),
            "--build-arg" => {
                if let Some((name, given)) = value().and_then(|value| value.split_once('='))
                    && !given.contains('$')
                {
                    found.args.push((name.to_owned(), given.to_owned()));
                }
            }
            "--platform" | "--network" | "--progress" | "--cache-from" | "--cache-to"
            | "--label" | "--secret" | "--ssh" | "--output" | "-o" => {
                value();
            }
            flag if flag.starts_with('-') => {}
            word => found.context = Some(word),
        }
    }
    Some(found)
}

fn repository_path(
    reader: &RevisionBlobReader<'_>,
    directory: &str,
    written: &str,
) -> Option<String> {
    let written = without_leading_variable(written);
    if written.contains('$') {
        return None;
    }
    [directory, "."]
        .into_iter()
        .filter_map(|base| within(base, written))
        .find(|path| path == "." || matches!(reader.path_entry_exists(path), Ok(true)))
}

pub(crate) fn build_lines(
    reader: &RevisionBlobReader<'_>,
    files: &ProjectFiles,
) -> Result<Vec<(String, ImageBuild)>, PreviewRejection> {
    let mut builds = Vec::new();
    for source in files.sources.iter().take(MAX_BUILD_SOURCES) {
        let Some(text) = read(reader, source)? else { continue };
        let directory = if ci_file(source) { "." } else { parent(source) };
        for line in logical_lines(&text) {
            let words = words(&line);
            let Some(line) = build_line(&words) else { continue };
            let Some(context) =
                line.context.and_then(|context| repository_path(reader, directory, context))
            else {
                continue;
            };
            let dockerfile = match line.dockerfile {
                Some(written) => repository_path(reader, directory, written),
                None => within(&context, "Dockerfile"),
            };
            let Some(dockerfile) = dockerfile.filter(|path| files.dockerfiles.contains(path))
            else {
                continue;
            };
            for tag in &line.tags {
                let build = ImageBuild {
                    dockerfile: dockerfile.clone(),
                    context: context.clone(),
                    target: line.target.map(str::to_owned),
                    args: line.args.clone(),
                    source: Some(source.clone()),
                };
                builds.push((image_repository(tag).to_owned(), build));
            }
        }
    }
    Ok(builds)
}

fn same_build(left: &ImageBuild, right: &ImageBuild) -> bool {
    (&left.dockerfile, &left.context, &left.target, &left.args)
        == (&right.dockerfile, &right.context, &right.target, &right.args)
}

pub(crate) fn chosen_builds(
    lines: &[(String, ImageBuild)],
    chosen: &BTreeMap<String, String>,
) -> BTreeMap<String, ImageBuild> {
    let mut matched: BTreeMap<&str, Vec<&ImageBuild>> = BTreeMap::new();
    for (image, build) in lines {
        let held = matched.entry(image).or_default();
        if !held.iter().any(|other| same_build(other, build)) {
            held.push(build);
        }
    }
    let mut builds: BTreeMap<String, ImageBuild> = matched
        .iter()
        .filter_map(|(image, held)| match held.as_slice() {
            [only] => Some(((*image).to_owned(), (*only).clone())),
            _ => None,
        })
        .collect();
    for (image, dockerfile) in chosen {
        if dockerfile.is_empty() {
            builds.remove(image);
            continue;
        }
        let written = matched
            .get(image.as_str())
            .and_then(|held| held.iter().find(|build| build.dockerfile == *dockerfile));
        let build = match written {
            Some(build) => (*build).clone(),
            None => ImageBuild {
                dockerfile: dockerfile.clone(),
                context: parent(dockerfile).to_owned(),
                target: None,
                args: Vec::new(),
                source: None,
            },
        };
        builds.insert(image.clone(), build);
    }
    builds
}

fn local_port(value: &str) -> Option<u16> {
    let address = value.split_once("://").map_or(value, |(_, address)| address);
    let address = address.split_once('/').map_or(address, |(host, _)| host);
    let (host, port) = address.rsplit_once(':')?;
    ["localhost", "127.0.0.1"].contains(&host).then(|| port.parse().ok())?
}

fn dev_line(line: &str, root: &str) -> Option<Vec<(String, String)>> {
    let words = words(line);
    let [first, directory, joined, rest @ ..] = words.as_slice() else { return None };
    let entered = within(".", directory)?;
    if first.trim_start_matches(['@', '-']) != "cd" || *joined != "&&" || entered != root {
        return None;
    }
    let manager = rest.iter().position(|word| PACKAGE_MANAGERS.contains(word))?;
    if !rest[manager..].contains(&DEV_SCRIPT) {
        return None;
    }
    rest[..manager]
        .iter()
        .map(|word| {
            let (name, value) = word.split_once('=')?;
            Some((name.to_owned(), value.trim_matches(['"', '\'']).to_owned()))
        })
        .collect()
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct FrontendLine {
    pub path: String,
    pub text: String,
    pub addresses: Vec<(String, String, u16)>,
}

pub(crate) fn frontend_line(
    reader: &RevisionBlobReader<'_>,
    root: &str,
) -> Result<Option<FrontendLine>, PreviewRejection> {
    let Some(text) = read(reader, FRONTEND_MANIFEST)? else { return Ok(None) };
    let Some(assigned) = logical_lines(&text).iter().find_map(|line| dev_line(line, root)) else {
        return Ok(None);
    };
    let addresses: Vec<_> = assigned
        .into_iter()
        .filter_map(|(name, value)| {
            let port = local_port(&value)?;
            Some((name, value, port))
        })
        .collect();
    Ok((!addresses.is_empty()).then(|| FrontendLine {
        path: FRONTEND_MANIFEST.to_owned(),
        text,
        addresses,
    }))
}
