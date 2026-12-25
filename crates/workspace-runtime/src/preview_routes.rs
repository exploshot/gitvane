use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::Serialize;
use serde_json::Value;
use shared_errors::Result;
use shared_types::preview::validate_preview_route;

pub const MAX_PREVIEW_FILE_ROUTES: usize = 8;
const MAX_ROUTE_SOURCE_FILES: usize = 5000;
const MAX_ROUTE_SOURCE_BYTES: usize = 32 * 1024 * 1024;
const MAX_ROUTE_EDGES: usize = 100_000;
const INTERNAL_ROUTE_PREFIX: &str = "/__gitvane";
const MANIFEST: &str = "package.json";
const DEPENDENCY_GROUPS: [&str; 2] = ["dependencies", "devDependencies"];
const DEPENDENCY_DIRECTORY: &str = "node_modules/";
const SOURCE_EXTENSIONS: [&str; 7] = ["js", "jsx", "ts", "tsx", "mjs", "vue", "svelte"];
const IMPORT_KEYWORDS: [&str; 3] = ["from", "import", "require"];
const INDEX_STEM: &str = "index";
const ALIASES: [(&str, &[&str]); 3] =
    [("@/", &["", "src/"]), ("~/", &["", "app/", "src/"]), ("$lib/", &["src/lib/"])];
const NEXT_APP_STEMS: [&str; 3] = ["page", "layout", "template"];
const SVELTE_PAGE: &str = "+page.svelte";
const SVELTE_LAYOUT: &str = "+layout.svelte";
const SVELTE_DATA: [&str; 4] = ["+page.js", "+page.ts", "+page.server.js", "+page.server.ts"];
const NUXT_COMPONENTS: [&str; 2] = ["components/", "app/components/"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreviewFileRoute {
    pub route: String,
    pub openable: bool,
}

#[derive(Clone, Copy)]
enum Framework {
    Next,
    SvelteKit,
    Nuxt,
}

type Sources = BTreeMap<String, String>;
type Importers = BTreeMap<usize, BTreeSet<usize>>;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PreviewFileRoutes {
    pub routes: Vec<PreviewFileRoute>,
    pub incomplete: bool,
}

pub fn shared_route(route: &str) -> bool {
    validate_preview_route(route).is_ok() && !route.starts_with(INTERNAL_ROUTE_PREFIX)
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct RouteIndex {
    source_prefix: String,
    files: Vec<String>,
    importers: Importers,
    routes: BTreeMap<usize, String>,
    incomplete: bool,
}

impl RouteIndex {
    pub fn read(
        repository_path: &str,
        revision: &str,
        source_prefix: &str,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let mut sources = Sources::new();
        let mut bytes_read = 0;
        let mut incomplete = false;
        for manifest in [true, false] {
            let mut scan = git_engine::TreeScan::default();
            git_engine::scan_tree(
                repository_path,
                Some(revision),
                &[],
                &mut scan,
                &|file| {
                    file.strip_prefix(source_prefix)
                        .is_some_and(|file| (file == MANIFEST) == manifest && read_for_routes(file))
                },
                checkpoint,
                &mut |file, bytes| {
                    bytes_read += bytes.len();
                    if let Some(file) = file.strip_prefix(source_prefix) {
                        sources
                            .insert(file.to_owned(), String::from_utf8_lossy(bytes).into_owned());
                    }
                    let more = sources.len() < MAX_ROUTE_SOURCE_FILES
                        && bytes_read < MAX_ROUTE_SOURCE_BYTES;
                    incomplete |= !more;
                    more
                },
            )?;
            incomplete |= scan.truncated;
        }
        let source_prefix = source_prefix.to_owned();
        let Some(framework) = framework(&sources) else {
            return Ok(Self { source_prefix, incomplete, ..Self::default() });
        };
        let routes = sources
            .keys()
            .enumerate()
            .filter_map(|(number, file)| Some((number, route_of(framework, file, &sources)?)))
            .collect();
        let (importers, edges_left_out) = importers(&sources, framework, checkpoint)?;
        let incomplete = incomplete || edges_left_out;
        let files = sources.into_keys().collect();
        Ok(Self { source_prefix, files, importers, routes, incomplete })
    }

    pub fn showing(&self, path: &str) -> PreviewFileRoutes {
        let incomplete = self.incomplete;
        let target = path
            .strip_prefix(self.source_prefix.as_str())
            .and_then(|path| self.files.binary_search_by(|file| file.as_str().cmp(path)).ok());
        let Some(target) = target else {
            return PreviewFileRoutes { routes: Vec::new(), incomplete };
        };
        let mut found = BTreeSet::new();
        let mut seen = BTreeSet::from([target]);
        let mut waiting = VecDeque::from([target]);
        while let Some(file) = waiting.pop_front() {
            if let Some(route) = self.routes.get(&file) {
                found.insert(route);
                continue;
            }
            for &importer in self.importers.get(&file).into_iter().flatten() {
                if seen.insert(importer) {
                    waiting.push_back(importer);
                }
            }
        }
        let routes = found
            .into_iter()
            .take(MAX_PREVIEW_FILE_ROUTES)
            .map(|route| PreviewFileRoute {
                openable: !route.contains('[') && shared_route(route),
                route: route.clone(),
            })
            .collect();
        PreviewFileRoutes { routes, incomplete }
    }
}

fn read_for_routes(file: &str) -> bool {
    !file.contains(DEPENDENCY_DIRECTORY)
        && (file == MANIFEST
            || split_extension(file).is_some_and(|(_, ext)| SOURCE_EXTENSIONS.contains(&ext)))
}

fn split_extension(file: &str) -> Option<(&str, &str)> {
    file.rsplit_once('.')
}

fn framework(sources: &Sources) -> Option<Framework> {
    let manifest: Value = serde_json::from_str(sources.get(MANIFEST)?).ok()?;
    let uses = |name: &str| DEPENDENCY_GROUPS.iter().any(|group| manifest[group][name].is_string());
    [("nuxt", Framework::Nuxt), ("@sveltejs/kit", Framework::SvelteKit), ("next", Framework::Next)]
        .into_iter()
        .find_map(|(name, framework)| uses(name).then_some(framework))
}

fn specifiers(source: &str) -> impl Iterator<Item = &str> {
    source.match_indices(['\'', '"']).filter_map(|(start, quote)| {
        let before = source[..start].trim_end().trim_end_matches('(').trim_end();
        if !IMPORT_KEYWORDS.iter().any(|keyword| before.ends_with(keyword)) {
            return None;
        }
        let (specifier, _) = source[start + quote.len()..].split_once(quote)?;
        Some(specifier).filter(|specifier| !specifier.contains('\n'))
    })
}

fn normalized(path: &str) -> Option<String> {
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            segment => segments.push(segment),
        }
    }
    Some(segments.join("/"))
}

fn module<'a>(sources: &'a Sources, path: &str) -> Option<&'a str> {
    let exact = std::iter::once(path.to_owned());
    let extended = SOURCE_EXTENSIONS.iter().map(|ext| format!("{path}.{ext}"));
    let index = SOURCE_EXTENSIONS.iter().map(|ext| format!("{path}/{INDEX_STEM}.{ext}"));
    exact
        .chain(extended)
        .chain(index)
        .find_map(|candidate| sources.get_key_value(&candidate).map(|(file, _)| file.as_str()))
}

fn resolve<'a>(sources: &'a Sources, from: &str, specifier: &str) -> Option<&'a str> {
    if specifier.starts_with('.') {
        let directory = from.rsplit_once('/').map_or("", |(directory, _)| directory);
        return module(sources, &normalized(&format!("{directory}/{specifier}"))?);
    }
    ALIASES.iter().find_map(|(alias, roots)| {
        let rest = specifier.strip_prefix(alias)?;
        roots.iter().find_map(|root| module(sources, &normalized(&format!("{root}{rest}"))?))
    })
}

fn pascal_case(name: &str) -> String {
    name.split(['/', '-', '_'])
        .flat_map(|word| {
            let mut letters = word.chars();
            letters.next().map(|first| first.to_ascii_uppercase()).into_iter().chain(letters)
        })
        .collect()
}

fn kebab_case(name: &str) -> String {
    let mut kebab = String::new();
    for (index, letter) in name.char_indices() {
        if letter.is_ascii_uppercase() && index > 0 {
            kebab.push('-');
        }
        kebab.push(letter.to_ascii_lowercase());
    }
    kebab
}

fn tags(source: &str) -> impl Iterator<Item = &str> {
    source.split('<').skip(1).filter_map(|rest| {
        let end = rest.find(|next: char| !(next.is_ascii_alphanumeric() || next == '-'))?;
        let (tag, after) = rest.split_at(end);
        after
            .starts_with(|next: char| next.is_whitespace() || next == '/' || next == '>')
            .then_some(tag)
    })
}

fn importers(
    sources: &Sources,
    framework: Framework,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<(Importers, bool)> {
    let components: BTreeMap<String, &str> = sources
        .keys()
        .filter(|_| matches!(framework, Framework::Nuxt))
        .filter_map(|file| {
            let name = NUXT_COMPONENTS.iter().find_map(|root| file.strip_prefix(root))?;
            let name = pascal_case(split_extension(name)?.0);
            Some([(kebab_case(&name), file.as_str()), (name, file.as_str())])
        })
        .flatten()
        .collect();
    let numbers: BTreeMap<&str, usize> = sources.keys().map(String::as_str).zip(0..).collect();
    let mut importers = Importers::new();
    let mut edges = 0;
    for (number, (file, source)) in sources.iter().enumerate() {
        checkpoint()?;
        let imported = specifiers(source).filter_map(|found| resolve(sources, file, found));
        let used = tags(source).filter_map(|tag| components.get(tag).copied());
        for target in imported.chain(used).filter_map(|target| numbers.get(target)) {
            if edges == MAX_ROUTE_EDGES {
                return Ok((importers, true));
            }
            edges += usize::from(importers.entry(*target).or_default().insert(number));
        }
    }
    Ok((importers, false))
}

fn joined<'a>(segments: impl Iterator<Item = &'a str>) -> String {
    let shown: Vec<&str> = segments
        .filter(|segment| !segment.is_empty())
        .filter(|segment| !(segment.starts_with('(') && segment.ends_with(')')))
        .filter(|segment| !segment.starts_with('@'))
        .collect();
    format!("/{}", shown.join("/"))
}

fn directory_route(directory: &str) -> String {
    joined(directory.split('/'))
}

fn file_route(file: &str) -> Option<String> {
    let (stem, _) = split_extension(file)?;
    let mut segments: Vec<&str> = stem.split('/').collect();
    segments.pop_if(|last| *last == INDEX_STEM);
    Some(joined(segments.into_iter()))
}

fn without_root<'a>(path: &'a str, root: &str) -> &'a str {
    match path.strip_prefix(root) {
        Some(below) => below,
        None => path,
    }
}

fn next_route(file: &str, directory: &str, name: &str, sources: &Sources) -> Option<String> {
    let file = without_root(file, "src/");
    if let Some(below) = file.strip_prefix("pages/") {
        let private = below.starts_with("api/") || name.starts_with('_');
        return (!private).then(|| file_route(below)).flatten();
    }
    let below = without_root(directory, "src/").strip_prefix("app")?;
    let (stem, _) = split_extension(name)?;
    let private = below.split('/').any(|segment| segment.starts_with('_'));
    let page = || {
        SOURCE_EXTENSIONS.iter().any(|ext| sources.contains_key(&format!("{directory}/page.{ext}")))
    };
    let shown = (below.is_empty() || below.starts_with('/'))
        && NEXT_APP_STEMS.contains(&stem)
        && !private
        && page();
    shown.then(|| directory_route(below))
}

fn route_of(framework: Framework, file: &str, sources: &Sources) -> Option<String> {
    let (directory, name) = file.rsplit_once('/')?;
    match framework {
        Framework::Next => next_route(file, directory, name, sources),
        Framework::SvelteKit => {
            let below = directory.strip_prefix("src/routes")?;
            let page = name == SVELTE_PAGE
                || SVELTE_DATA.contains(&name)
                || (name == SVELTE_LAYOUT
                    && sources.contains_key(&format!("{directory}/{SVELTE_PAGE}")));
            page.then(|| directory_route(below))
        }
        Framework::Nuxt => {
            let below = without_root(file, "app/").strip_prefix("pages/")?;
            below.ends_with(".vue").then(|| file_route(below)).flatten()
        }
    }
}
