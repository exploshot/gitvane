use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, Result};
use shared_types::{
    ReviewChangeKind, ReviewDerivationRule, ReviewNodeId, ReviewOrderRuleTable, ReviewRelation,
    ReviewRelationEvidence, ReviewRelationKind, ReviewRole,
};

use crate::tokens::{HunkTokens, path_directory, path_extension, path_stem, test_subject_stem};

const RUST_MODULE_SEPARATOR: &str = "::";
const RUST_CRATE_ROOT: &str = "crate";
const RUST_SELF_ROOT: &str = "self";
const RUST_SUPER_ROOT: &str = "super";
const RUST_SOURCE_DIRECTORY: &str = "src";
const RUST_SOURCE_PREFIX: &str = "src/";
const RUST_SOURCE_SEPARATOR: &str = "/src/";
const RUST_BIN_DIRECTORY: &str = "bin";
const RUST_LIBRARY_ROOT: &str = "lib.rs";
const RUST_BINARY_ROOT: &str = "main.rs";
const RUST_DIRECTORY_MODULE: &str = "mod.rs";
const RUST_MODULE_FILE_SUFFIX: &str = ".rs";
const RUST_MODULE_DIRECTORY_SUFFIX: &str = "/mod.rs";
const SCRIPT_INDEX_SUFFIX: &str = "/index";
const JAVASCRIPT_RESOLUTION_EXTENSIONS: [&str; 2] = ["js", "jsx"];
const JSX_RESOLUTION_EXTENSION: &str = ".jsx";
const TSX_RESOLUTION_EXTENSION: &str = ".tsx";
const TYPESCRIPT_DECLARATION_SUFFIX: &str = ".d.ts";
const TYPESCRIPT_EXTENSIONS: [&str; 2] = ["ts", "tsx"];
const RELATIVE_SELF: &str = ".";
const RELATIVE_PARENT: &str = "..";
const MAX_IMPORT_SEGMENTS: usize = 16;
const RUST_IMPORT_SEGMENT_LIMIT_REASON: &str =
    "review Rust import exceeds the segment resolution limit";
const MAX_REVIEW_RELATION_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_TEST_SUBJECT_INDEX_PREFIXES: usize = 65_536;
const MAX_TEST_SUBJECT_INDEX_BYTES: usize = 16 * 1024 * 1024;
const MAX_DERIVATION_GLOB_WORK: usize = 256 * 1024 * 1024;
const DERIVATION_GLOB_WORK_LIMIT_REASON: &str =
    "review derivation glob matching exceeds the aggregate work limit";
const TEST_SUBJECT_INDEX_ENTRY_OVERHEAD_BYTES: usize =
    std::mem::size_of::<(String, String)>() + std::mem::size_of::<usize>() * 4;
const GLOB_ANY: char = '*';
const GLOB_ONE: char = '?';
const GLOB_CLASS_START: char = '[';
const GLOB_CLASS_END: char = ']';
const GLOB_CLASS_RANGE: char = '-';
const SCRIPT_STRIPPED_EXTENSIONS: [&str; 8] =
    ["ts", "tsx", "js", "jsx", "mjs", "cjs", "vue", "json"];

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

#[derive(Debug, Clone)]
pub(crate) struct SectionFacts {
    pub id: String,
    pub content_anchor: String,
    pub change_kind: ReviewChangeKind,
    pub tokens: HunkTokens,
}

#[derive(Debug, Clone)]
pub(crate) struct FileFacts {
    pub id: String,
    pub path: String,
    pub change_kind: ReviewChangeKind,
    pub sections: Vec<SectionFacts>,
}

#[derive(Debug, Clone)]
pub(crate) struct NodeFacts {
    pub node_id: ReviewNodeId,
    pub file_index: usize,
    pub section_index: Option<usize>,
    pub path: String,
    pub change_kind: ReviewChangeKind,
    pub changed_lines: u64,
    pub additions: u64,
    pub deletions: u64,
    pub public_surface: bool,
    pub function_context: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Edge {
    pub target: usize,
    pub kind: ReviewRelationKind,
    pub weight: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct RelationGraph {
    pub nodes: Vec<NodeFacts>,
    pub relations: Vec<ReviewRelation>,
    pub relations_truncated: bool,
    pub out_edges: Vec<BTreeSet<Edge>>,
    pub in_edges: Vec<BTreeSet<Edge>>,
    pub roles: Vec<ReviewRole>,
    pub shared_symbols: Vec<BTreeMap<String, u32>>,
    pub evidence: BTreeMap<(usize, usize, ReviewRelationKind), ReviewRelationEvidence>,
    pub file_nodes: usize,
    pub test_subject_directory_lookups: usize,
}

impl RelationGraph {
    pub fn facts(&self, index: usize) -> Result<&NodeFacts> {
        self.nodes.get(index).ok_or_else(|| invalid("review relation graph node is unavailable"))
    }

    pub fn role(&self, index: usize) -> Result<ReviewRole> {
        self.roles
            .get(index)
            .copied()
            .ok_or_else(|| invalid("review relation graph role is unavailable"))
    }

    pub fn incoming(&self, index: usize) -> Result<&BTreeSet<Edge>> {
        self.in_edges
            .get(index)
            .ok_or_else(|| invalid("review relation graph adjacency is unavailable"))
    }

    pub fn outgoing(&self, index: usize) -> Result<&BTreeSet<Edge>> {
        self.out_edges
            .get(index)
            .ok_or_else(|| invalid("review relation graph adjacency is unavailable"))
    }

    pub fn symbols(&self, index: usize) -> Result<&BTreeMap<String, u32>> {
        self.shared_symbols
            .get(index)
            .ok_or_else(|| invalid("review relation graph symbol evidence is unavailable"))
    }

    pub fn evidence_for(
        &self,
        from: usize,
        to: usize,
        kind: ReviewRelationKind,
    ) -> Result<&ReviewRelationEvidence> {
        self.evidence
            .get(&(from, to, kind))
            .ok_or_else(|| invalid("review relation evidence is unavailable"))
    }
}

type EvidenceKey = (ReviewNodeId, ReviewNodeId, ReviewRelationKind);

struct RelationBuilder {
    entries: BTreeMap<EvidenceKey, (String, ReviewRelationEvidence)>,
    occupied_bytes: usize,
    truncated: bool,
}

impl RelationBuilder {
    fn new() -> Self {
        Self { entries: BTreeMap::new(), occupied_bytes: 0, truncated: false }
    }

    fn insert(
        &mut self,
        from: &ReviewNodeId,
        to: &ReviewNodeId,
        kind: ReviewRelationKind,
        discriminator: String,
        evidence: ReviewRelationEvidence,
    ) {
        if from == to {
            return;
        }
        let key = (from.clone(), to.clone(), kind);
        match self.entries.get(&key) {
            Some((existing, _)) if existing.as_str() <= discriminator.as_str() => {}
            _ => {
                let previous = match self.entries.get(&key) {
                    Some((previous_discriminator, previous_evidence)) => {
                        relation_entry_bytes(&key, previous_discriminator, previous_evidence)
                    }
                    None => 0,
                };
                let candidate = relation_entry_bytes(&key, &discriminator, &evidence);
                let next = self
                    .occupied_bytes
                    .checked_sub(previous)
                    .and_then(|bytes| bytes.checked_add(candidate));
                let Some(next) = next else {
                    self.truncated = true;
                    return;
                };
                if next > MAX_REVIEW_RELATION_MEMORY_BYTES {
                    self.truncated = true;
                    return;
                }
                self.occupied_bytes = next;
                self.entries.insert(key, (discriminator, evidence));
            }
        }
    }
}

fn relation_entry_bytes(
    key: &EvidenceKey,
    discriminator: &str,
    evidence: &ReviewRelationEvidence,
) -> usize {
    fn node_bytes(node: &ReviewNodeId) -> usize {
        match node {
            ReviewNodeId::File { file_id } => file_id.len(),
            ReviewNodeId::Section { file_id, section_id } => file_id.len() + section_id.len(),
        }
    }
    let evidence_bytes = match evidence {
        ReviewRelationEvidence::SharedSymbol { symbol } => symbol.len(),
        ReviewRelationEvidence::ImportSpecifier { specifier } => specifier.len(),
        ReviewRelationEvidence::PathAffinity { shared_prefix } => shared_prefix.len(),
        ReviewRelationEvidence::DerivationRule { source_glob, derived_glob } => {
            source_glob.len() + derived_glob.len()
        }
    };
    std::mem::size_of::<(EvidenceKey, (String, ReviewRelationEvidence))>()
        + node_bytes(&key.0)
        + node_bytes(&key.1)
        + discriminator.len()
        + evidence_bytes
}

fn relation_weight(table: &ReviewOrderRuleTable, kind: ReviewRelationKind) -> Result<i64> {
    table
        .relation_weights
        .iter()
        .find(|entry| entry.kind == kind)
        .map(|entry| entry.weight)
        .ok_or_else(|| invalid("review order rule table omits a relation weight"))
}

fn shared_directory(left: &str, right: &str) -> String {
    let mut prefix = Vec::new();
    let mut right_components = path_directory(right).split('/');
    for component in path_directory(left).split('/') {
        match right_components.next() {
            Some(other) if other == component && !component.is_empty() => prefix.push(component),
            _ => break,
        }
    }
    prefix.join("/")
}

pub(crate) fn glob_matches(pattern: &str, value: &str, remaining_work: &mut usize) -> Result<bool> {
    consume_glob_work(remaining_work, pattern.len().saturating_add(value.len()))?;
    let pattern = pattern.chars().collect::<Vec<_>>();
    let value = value.chars().collect::<Vec<_>>();
    let mut pattern_index = 0usize;
    let mut value_index = 0usize;
    let mut star = None;
    let mut resume = 0usize;
    while value_index < value.len() {
        consume_glob_work(remaining_work, 1)?;
        match pattern.get(pattern_index) {
            Some(&GLOB_ANY) => {
                star = Some(pattern_index);
                resume = value_index;
                pattern_index += 1;
            }
            Some(&GLOB_ONE) => {
                pattern_index += 1;
                value_index += 1;
            }
            Some(&GLOB_CLASS_START) => {
                if let Some((end, matches)) =
                    glob_class_matches(&pattern, pattern_index, value[value_index], remaining_work)?
                {
                    if matches {
                        pattern_index = end;
                        value_index += 1;
                        continue;
                    }
                    match star {
                        Some(position) => {
                            pattern_index = position + 1;
                            resume += 1;
                            value_index = resume;
                        }
                        None => return Ok(false),
                    }
                } else if pattern[pattern_index] == value[value_index] {
                    pattern_index += 1;
                    value_index += 1;
                } else {
                    match star {
                        Some(position) => {
                            pattern_index = position + 1;
                            resume += 1;
                            value_index = resume;
                        }
                        None => return Ok(false),
                    }
                }
            }
            Some(character) if *character == value[value_index] => {
                pattern_index += 1;
                value_index += 1;
            }
            _ => match star {
                Some(position) => {
                    pattern_index = position + 1;
                    resume += 1;
                    value_index = resume;
                }
                None => return Ok(false),
            },
        }
    }
    for character in &pattern[pattern_index..] {
        consume_glob_work(remaining_work, 1)?;
        if *character != GLOB_ANY {
            return Ok(false);
        }
    }
    Ok(true)
}

fn glob_class_matches(
    pattern: &[char],
    start: usize,
    value: char,
    remaining_work: &mut usize,
) -> Result<Option<(usize, bool)>> {
    let mut end = None;
    for (index, character) in pattern.iter().enumerate().skip(start + 1) {
        consume_glob_work(remaining_work, 1)?;
        if *character == GLOB_CLASS_END {
            end = Some(index);
            break;
        }
    }
    let Some(end) = end else {
        return Ok(None);
    };
    if end == start + 1 {
        return Ok(None);
    }
    let mut matched = false;
    let mut index = start + 1;
    while index < end {
        consume_glob_work(remaining_work, 1)?;
        if index + 2 < end && pattern[index + 1] == GLOB_CLASS_RANGE {
            matched = matched || (pattern[index]..=pattern[index + 2]).contains(&value);
            index += 3;
        } else {
            matched = matched || pattern[index] == value;
            index += 1;
        }
    }
    Ok(Some((end + 1, matched)))
}

fn consume_glob_work(remaining: &mut usize, work: usize) -> Result<()> {
    if work > *remaining {
        return Err(invalid(DERIVATION_GLOB_WORK_LIMIT_REASON));
    }
    *remaining -= work;
    Ok(())
}

fn rust_import_candidates(
    importer: &str,
    specifier: &str,
    module_declaration: bool,
    module_scope: &[String],
) -> Result<Vec<String>> {
    if !importer.ends_with(RUST_MODULE_FILE_SUFFIX) {
        return Ok(Vec::new());
    }
    let source_root = if importer.starts_with(RUST_SOURCE_PREFIX) {
        RUST_SOURCE_DIRECTORY.to_string()
    } else {
        let Some((prefix, _)) = importer.split_once(RUST_SOURCE_SEPARATOR) else {
            return Ok(Vec::new());
        };
        format!("{prefix}/{RUST_SOURCE_DIRECTORY}")
    };
    let bin_prefix = format!("{source_root}/{RUST_BIN_DIRECTORY}/");
    let crate_root = match importer.strip_prefix(&bin_prefix) {
        Some(relative) => match relative.split_once('/') {
            Some((binary, _)) => format!("{bin_prefix}{binary}"),
            None => format!("{bin_prefix}{}", relative.trim_end_matches(RUST_MODULE_FILE_SUFFIX)),
        },
        None => source_root,
    };
    let filename = importer.rsplit('/').next();
    let module_directory = match filename {
        Some(RUST_LIBRARY_ROOT | RUST_BINARY_ROOT | RUST_DIRECTORY_MODULE) => {
            path_directory(importer).to_string()
        }
        Some(_) => importer.trim_end_matches(RUST_MODULE_FILE_SUFFIX).to_string(),
        None => return Ok(Vec::new()),
    };
    let module_directory = if importer == format!("{crate_root}{RUST_MODULE_FILE_SUFFIX}") {
        crate_root.clone()
    } else {
        module_directory
    };
    let module_directory =
        module_scope.iter().fold(module_directory, |base, name| format!("{base}/{name}"));
    let segments = specifier
        .split(RUST_MODULE_SEPARATOR)
        .filter(|segment| !segment.is_empty())
        .take(MAX_IMPORT_SEGMENTS + 1)
        .collect::<Vec<_>>();
    if segments.len() > MAX_IMPORT_SEGMENTS {
        return Err(invalid(RUST_IMPORT_SEGMENT_LIMIT_REASON));
    }
    let mut first = 0;
    let mut base = match segments.first().copied() {
        Some(RUST_CRATE_ROOT) => {
            first = 1;
            crate_root.clone()
        }
        Some(RUST_SELF_ROOT) => {
            first = 1;
            module_directory.clone()
        }
        Some(RUST_SUPER_ROOT) => module_directory.clone(),
        _ => module_directory.clone(),
    };
    while segments.get(first).copied() == Some(RUST_SUPER_ROOT) {
        if base == crate_root {
            return Ok(Vec::new());
        }
        let Some((parent, _)) = base.rsplit_once('/') else {
            return Ok(Vec::new());
        };
        base = parent.to_string();
        first += 1;
    }
    let mut candidates = Vec::new();
    for length in (first + 1..=segments.len()).rev() {
        let joined = segments[first..length].join("/");
        candidates.push(format!("{base}/{joined}{RUST_MODULE_FILE_SUFFIX}"));
        candidates.push(format!("{base}/{joined}{RUST_MODULE_DIRECTORY_SUFFIX}"));
    }
    if !module_declaration && first == 0 && base != crate_root {
        for length in (1..=segments.len()).rev() {
            let joined = segments[..length].join("/");
            candidates.push(format!("{crate_root}/{joined}{RUST_MODULE_FILE_SUFFIX}"));
            candidates.push(format!("{crate_root}/{joined}{RUST_MODULE_DIRECTORY_SUFFIX}"));
        }
    }
    Ok(candidates)
}

fn script_import_candidate(importer: &str, specifier: &str) -> Option<String> {
    if !specifier.starts_with(RELATIVE_SELF) {
        return None;
    }
    let segments = specifier.split('/').filter(|segment| !segment.is_empty()).collect::<Vec<_>>();
    if segments.len() > MAX_IMPORT_SEGMENTS {
        return None;
    }
    let mut components = path_directory(importer)
        .split('/')
        .filter(|component| !component.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    for segment in segments {
        match segment {
            RELATIVE_SELF => {}
            RELATIVE_PARENT => {
                components.pop()?;
            }
            _ => components.push(segment.to_string()),
        }
    }
    Some(components.join("/"))
}

fn script_resolution_key(path: &str) -> String {
    let lowercase = path.to_ascii_lowercase();
    if lowercase.ends_with(TYPESCRIPT_DECLARATION_SUFFIX) {
        return path[..path.len() - TYPESCRIPT_DECLARATION_SUFFIX.len()].to_string();
    }
    let stripped = match path.rsplit_once('.') {
        Some((head, extension))
            if SCRIPT_STRIPPED_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()) =>
        {
            head
        }
        _ => path,
    };
    stripped.to_string()
}

fn derivation_evidence(rule: &ReviewDerivationRule) -> ReviewRelationEvidence {
    ReviewRelationEvidence::DerivationRule {
        source_glob: rule.source_glob.clone(),
        derived_glob: rule.derived_glob.clone(),
    }
}

fn test_kind(kind: ReviewChangeKind) -> bool {
    matches!(kind, ReviewChangeKind::Test | ReviewChangeKind::Storybook)
}

fn derived_kind(kind: ReviewChangeKind) -> bool {
    matches!(
        kind,
        ReviewChangeKind::Docs
            | ReviewChangeKind::Generated
            | ReviewChangeKind::Snapshot
            | ReviewChangeKind::Formatting
    )
}

fn build_nodes(files: &[&FileFacts]) -> Vec<NodeFacts> {
    let mut nodes = Vec::new();
    for (file_index, file) in files.iter().enumerate() {
        let mut additions = 0u64;
        let mut deletions = 0u64;
        let mut public_surface = false;
        for section in &file.sections {
            additions = additions.saturating_add(section.tokens.additions);
            deletions = deletions.saturating_add(section.tokens.deletions);
            public_surface = public_surface || section.tokens.public_surface;
        }
        nodes.push(NodeFacts {
            node_id: ReviewNodeId::File { file_id: file.id.clone() },
            file_index,
            section_index: None,
            path: file.path.clone(),
            change_kind: file.change_kind,
            changed_lines: additions.saturating_add(deletions),
            additions,
            deletions,
            public_surface,
            function_context: None,
        });
    }
    for (file_index, file) in files.iter().enumerate() {
        for (section_index, section) in file.sections.iter().enumerate() {
            nodes.push(NodeFacts {
                node_id: ReviewNodeId::Section {
                    file_id: file.id.clone(),
                    section_id: section.id.clone(),
                },
                file_index,
                section_index: Some(section_index),
                path: file.path.clone(),
                change_kind: section.change_kind,
                changed_lines: section.tokens.additions.saturating_add(section.tokens.deletions),
                additions: section.tokens.additions,
                deletions: section.tokens.deletions,
                public_surface: section.tokens.public_surface,
                function_context: section.tokens.function_context.clone(),
            });
        }
    }
    nodes
}

fn symbol_relations(
    files: &[&FileFacts],
    nodes: &[NodeFacts],
    file_nodes: usize,
    table: &ReviewOrderRuleTable,
    builder: &mut RelationBuilder,
) -> Result<()> {
    let fanout = usize::try_from(table.maximum_symbol_fanout)
        .map_err(|_| invalid("review symbol fanout bound is invalid"))?;
    let mut definitions: BTreeMap<&str, Vec<(usize, Option<&str>)>> = BTreeMap::new();
    let mut references: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (offset, node) in nodes.iter().enumerate().skip(file_nodes) {
        let Some(section_index) = node.section_index else {
            continue;
        };
        let Some(section) =
            files.get(node.file_index).and_then(|file| file.sections.get(section_index))
        else {
            continue;
        };
        for (symbol, owner) in &section.tokens.definitions {
            definitions.entry(symbol.as_str()).or_default().push((offset, owner.as_deref()));
        }
        for symbol in &section.tokens.references {
            references.entry(symbol.as_str()).or_default().push(offset);
        }
    }
    let file_indices = nodes
        .iter()
        .take(file_nodes)
        .enumerate()
        .map(|(index, node)| (&node.node_id, index))
        .collect::<BTreeMap<_, _>>();
    let mut supported = BTreeSet::new();
    for (from, to, kind) in builder.entries.keys() {
        if matches!(kind, ReviewRelationKind::ModuleImport | ReviewRelationKind::TestSubject) {
            let from = *file_indices
                .get(from)
                .ok_or_else(|| invalid("review support source is unavailable"))?;
            let to = *file_indices
                .get(to)
                .ok_or_else(|| invalid("review support target is unavailable"))?;
            supported.insert((from, to));
            supported.insert((to, from));
        }
    }
    for (symbol, definers) in &definitions {
        let Some(referrers) = references.get(symbol) else {
            continue;
        };
        if definers.len() > fanout || referrers.len() > fanout {
            continue;
        }
        let defining_files =
            definers.iter().map(|(index, _)| nodes[*index].file_index).collect::<BTreeSet<_>>();
        let mut named_files = defining_files
            .iter()
            .copied()
            .filter(|index| path_stem(&files[*index].path) == Some(*symbol));
        let named = named_files.next().filter(|_| named_files.next().is_none());
        for (definer, owner) in definers {
            let definer_file = nodes[*definer].file_index;
            if named.is_some_and(|named| named != definer_file) {
                continue;
            }
            for referrer in referrers {
                if builder.truncated {
                    return Ok(());
                }
                let referrer_file = nodes[*referrer].file_index;
                if definer == referrer
                    || (defining_files.len() > 1
                        && named.is_none()
                        && definer_file != referrer_file
                        && !supported.contains(&(definer_file, referrer_file)))
                {
                    continue;
                }
                let section_index = nodes[*referrer]
                    .section_index
                    .ok_or_else(|| invalid("review symbol referrer section is unavailable"))?;
                if owner.is_some_and(|owner| {
                    !files[referrer_file].sections[section_index].tokens.references.contains(owner)
                }) {
                    continue;
                }
                let evidence =
                    ReviewRelationEvidence::SharedSymbol { symbol: (*symbol).to_owned() };
                builder.insert(
                    &nodes[*definer].node_id,
                    &nodes[*referrer].node_id,
                    ReviewRelationKind::SymbolDefUse,
                    (*symbol).to_owned(),
                    evidence.clone(),
                );
                if definer_file != referrer_file {
                    builder.insert(
                        &nodes[definer_file].node_id,
                        &nodes[referrer_file].node_id,
                        ReviewRelationKind::SymbolDefUse,
                        (*symbol).to_owned(),
                        evidence,
                    );
                }
            }
        }
    }
    Ok(())
}

fn import_relations(
    files: &[&FileFacts],
    nodes: &[NodeFacts],
    builder: &mut RelationBuilder,
) -> Result<()> {
    let mut by_path: BTreeMap<&str, usize> = BTreeMap::new();
    let mut by_script_key: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_typescript_key: BTreeMap<String, usize> = BTreeMap::new();
    for (index, file) in files.iter().enumerate() {
        by_path.insert(file.path.as_str(), index);
        let declaration = file.path.to_ascii_lowercase().ends_with(TYPESCRIPT_DECLARATION_SUFFIX);
        if !declaration {
            by_script_key.entry(script_resolution_key(&file.path)).or_insert(index);
        }
        if !declaration
            && path_extension(&file.path)
                .is_some_and(|extension| TYPESCRIPT_EXTENSIONS.contains(&extension))
        {
            by_typescript_key.entry(script_resolution_key(&file.path)).or_insert(index);
        }
    }
    for (index, file) in files.iter().enumerate() {
        if file.path.to_ascii_lowercase().ends_with(TYPESCRIPT_DECLARATION_SUFFIX) {
            by_script_key.entry(script_resolution_key(&file.path)).or_insert(index);
            by_typescript_key.entry(script_resolution_key(&file.path)).or_insert(index);
        }
    }
    for (importer_index, file) in files.iter().enumerate() {
        for section in &file.sections {
            for ((specifier, module_scope), module_declaration) in
                section.tokens.import_specifiers.iter().map(|specifier| (specifier, false)).chain(
                    section.tokens.module_specifiers.iter().map(|specifier| (specifier, true)),
                )
            {
                if builder.truncated {
                    return Ok(());
                }
                let mut target = None;
                for candidate in
                    rust_import_candidates(&file.path, specifier, module_declaration, module_scope)?
                {
                    let matched = by_path.get(candidate.as_str()).copied();
                    if matched.is_some() {
                        target = matched;
                        break;
                    }
                }
                if target.is_none()
                    && let Some(resolved) = script_import_candidate(&file.path, specifier)
                {
                    target = by_path.get(resolved.as_str()).copied();
                    if target.is_none() && script_resolution_key(&resolved) == resolved {
                        let resolved_key = script_resolution_key(&resolved);
                        target = by_script_key
                            .get(&resolved_key)
                            .or_else(|| {
                                by_script_key.get(&format!("{resolved_key}{SCRIPT_INDEX_SUFFIX}"))
                            })
                            .copied();
                    }
                    if target.is_none()
                        && resolved.ends_with(JSX_RESOLUTION_EXTENSION)
                        && let Some(stem) = resolved.strip_suffix(JSX_RESOLUTION_EXTENSION)
                    {
                        let typescript_react_path = format!("{stem}{TSX_RESOLUTION_EXTENSION}");
                        target = by_path.get(typescript_react_path.as_str()).copied();
                    }
                    if target.is_none()
                        && path_extension(&resolved).is_some_and(|extension| {
                            JAVASCRIPT_RESOLUTION_EXTENSIONS.contains(&extension)
                        })
                        && let Some((typescript_key, _)) = resolved.rsplit_once('.')
                    {
                        target = by_typescript_key.get(typescript_key).copied();
                    }
                }
                let Some(target) = target.filter(|index| *index != importer_index) else {
                    continue;
                };
                builder.insert(
                    &nodes[target].node_id,
                    &nodes[importer_index].node_id,
                    ReviewRelationKind::ModuleImport,
                    specifier.clone(),
                    ReviewRelationEvidence::ImportSpecifier { specifier: specifier.clone() },
                );
            }
        }
    }
    Ok(())
}

fn test_relations(
    files: &[&FileFacts],
    nodes: &[NodeFacts],
    builder: &mut RelationBuilder,
) -> usize {
    let mut prefix_count = 0usize;
    let mut index_bytes = 0usize;
    for file in files.iter().filter(|file| !test_kind(file.change_kind)) {
        let Some(stem) = path_stem(&file.path) else {
            continue;
        };
        for directory in directory_prefixes(&file.path) {
            prefix_count = prefix_count.saturating_add(1);
            index_bytes = index_bytes.saturating_add(
                stem.len()
                    .saturating_add(directory.len())
                    .saturating_add(TEST_SUBJECT_INDEX_ENTRY_OVERHEAD_BYTES),
            );
            if prefix_count > MAX_TEST_SUBJECT_INDEX_PREFIXES
                || index_bytes > MAX_TEST_SUBJECT_INDEX_BYTES
            {
                builder.truncated = true;
                return 0;
            }
        }
    }
    let mut subjects: BTreeMap<String, BTreeMap<String, Vec<usize>>> = BTreeMap::new();
    for (index, file) in files.iter().enumerate() {
        if test_kind(file.change_kind) {
            continue;
        }
        if let Some(stem) = path_stem(&file.path) {
            for directory in directory_prefixes(&file.path) {
                subjects
                    .entry(stem.to_owned())
                    .or_default()
                    .entry(directory.to_owned())
                    .or_default()
                    .push(index);
            }
        }
    }
    let mut directory_lookups = 0usize;
    for (test_index, file) in files.iter().enumerate() {
        if builder.truncated {
            return directory_lookups;
        }
        if !test_kind(file.change_kind) {
            continue;
        }
        let Some(stem) = test_subject_stem(&file.path).or_else(|| path_stem(&file.path)) else {
            continue;
        };
        let test_extension = path_extension(&file.path).map(str::to_ascii_lowercase);
        let mut subject_index = None;
        for directory in directory_prefixes(&file.path).into_iter().rev() {
            directory_lookups = directory_lookups.saturating_add(1);
            if let Some(candidates) =
                subjects.get(stem).and_then(|directories| directories.get(directory))
            {
                let matching_extensions = candidates
                    .iter()
                    .filter(|index| {
                        path_extension(&files[**index].path).is_some_and(|extension| {
                            Some(extension.to_ascii_lowercase()) == test_extension
                        })
                    })
                    .copied()
                    .collect::<Vec<_>>();
                subject_index = match matching_extensions.as_slice() {
                    [index] => Some(*index),
                    [] if test_extension.as_deref() == Some("cs") => continue,
                    [] if candidates.len() == 1 => candidates.first().copied(),
                    [] | [_, _, ..] => None,
                };
                break;
            }
        }
        let Some(subject_index) = subject_index else {
            continue;
        };
        let shared_prefix = shared_directory(&files[subject_index].path, &file.path);
        builder.insert(
            &nodes[subject_index].node_id,
            &nodes[test_index].node_id,
            ReviewRelationKind::TestSubject,
            stem.to_owned(),
            ReviewRelationEvidence::PathAffinity { shared_prefix },
        );
    }
    directory_lookups
}

fn directory_prefixes(path: &str) -> Vec<&str> {
    let directory = path_directory(path);
    let mut prefixes = vec![""];
    let mut end = 0usize;
    for component in directory.split('/') {
        if component.is_empty() {
            continue;
        }
        if end > 0 {
            end = end.saturating_add(1);
        }
        end = end.saturating_add(component.len());
        prefixes.push(&directory[..end]);
    }
    prefixes
}

fn derivation_relations(
    files: &[&FileFacts],
    nodes: &[NodeFacts],
    table: &ReviewOrderRuleTable,
    builder: &mut RelationBuilder,
) -> Result<()> {
    let mut remaining_work = MAX_DERIVATION_GLOB_WORK;
    for rule in &table.derivations {
        if !matches!(
            rule.kind,
            ReviewRelationKind::GeneratedFrom | ReviewRelationKind::ConfigConsumer
        ) {
            continue;
        }
        let mut sources = Vec::new();
        let mut derived = Vec::new();
        for (index, file) in files.iter().enumerate() {
            if glob_matches(&rule.source_glob, &file.path, &mut remaining_work)? {
                sources.push(index);
            }
            if glob_matches(&rule.derived_glob, &file.path, &mut remaining_work)? {
                derived.push(index);
            }
        }
        for source in &sources {
            for target in &derived {
                if builder.truncated {
                    return Ok(());
                }
                builder.insert(
                    &nodes[*source].node_id,
                    &nodes[*target].node_id,
                    rule.kind,
                    format!("{}\u{1f}{}", rule.source_glob, rule.derived_glob),
                    derivation_evidence(rule),
                );
            }
        }
    }
    Ok(())
}

fn sibling_relations(files: &[&FileFacts], nodes: &[NodeFacts], builder: &mut RelationBuilder) {
    let incident = builder
        .entries
        .keys()
        .flat_map(|(from, to, _)| [from.clone(), to.clone()])
        .collect::<BTreeSet<_>>();
    let mut by_directory: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, file) in files.iter().enumerate() {
        by_directory.entry(path_directory(&file.path)).or_default().push(index);
    }
    let mut pending = Vec::new();
    for (index, file) in files.iter().enumerate() {
        if builder.truncated {
            return;
        }
        if incident.contains(&nodes[index].node_id) {
            continue;
        }
        let directory = path_directory(&file.path);
        let Some(partner) = by_directory
            .get(directory)
            .and_then(|group| group.iter().find(|candidate| **candidate != index))
        else {
            continue;
        };
        let (from, to) = match files[*partner].path < file.path {
            true => (*partner, index),
            false => (index, *partner),
        };
        pending.push((from, to, directory.to_owned()));
    }
    for (from, to, directory) in pending {
        if builder.truncated {
            return;
        }
        builder.insert(
            &nodes[from].node_id,
            &nodes[to].node_id,
            ReviewRelationKind::SiblingPath,
            directory.clone(),
            ReviewRelationEvidence::PathAffinity { shared_prefix: directory },
        );
    }
}

fn derive_role(facts: &NodeFacts, has_out: bool, has_in: bool, test_target: bool) -> ReviewRole {
    if !has_out && !has_in {
        return ReviewRole::Isolated;
    }
    if test_kind(facts.change_kind) || test_target {
        return ReviewRole::Test;
    }
    if derived_kind(facts.change_kind) {
        return ReviewRole::Derived;
    }
    match (has_out, has_in) {
        (true, false) => ReviewRole::Contract,
        (false, true) => ReviewRole::Caller,
        (false, false) => ReviewRole::Isolated,
        (true, true) => ReviewRole::Core,
    }
}

pub(crate) fn build(files: &[&FileFacts], table: &ReviewOrderRuleTable) -> Result<RelationGraph> {
    let nodes = build_nodes(files);
    let file_nodes = files.len();
    let mut builder = RelationBuilder::new();
    import_relations(files, &nodes, &mut builder)?;
    let test_subject_directory_lookups = test_relations(files, &nodes, &mut builder);
    symbol_relations(files, &nodes, file_nodes, table, &mut builder)?;
    derivation_relations(files, &nodes, table, &mut builder)?;
    sibling_relations(files, &nodes, &mut builder);

    let index_of = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.node_id.clone(), index))
        .collect::<BTreeMap<_, _>>();
    let mut relations = Vec::new();
    let mut out_edges = vec![BTreeSet::new(); nodes.len()];
    let mut in_edges = vec![BTreeSet::new(); nodes.len()];
    let mut shared_symbols = vec![BTreeMap::new(); nodes.len()];
    let mut evidence_by_edge = BTreeMap::new();
    let mut test_targets = BTreeSet::new();
    let relations_truncated = builder.truncated;
    for ((from_node_id, to_node_id, kind), (_, evidence)) in builder.entries {
        let weight = relation_weight(table, kind)?;
        let from = *index_of
            .get(&from_node_id)
            .ok_or_else(|| invalid("review relation source node is unavailable"))?;
        let to = *index_of
            .get(&to_node_id)
            .ok_or_else(|| invalid("review relation target node is unavailable"))?;
        out_edges[from].insert(Edge { target: to, kind, weight });
        in_edges[to].insert(Edge { target: from, kind, weight });
        if kind == ReviewRelationKind::TestSubject {
            test_targets.insert(to);
        }
        if let ReviewRelationEvidence::SharedSymbol { symbol } = &evidence {
            let counter = shared_symbols[from].entry(symbol.clone()).or_insert(0u32);
            *counter = counter.saturating_add(1);
        }
        evidence_by_edge.insert((from, to, kind), evidence.clone());
        relations.push(ReviewRelation { from_node_id, to_node_id, kind, weight, evidence });
    }
    let roles = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let has_out =
                out_edges[index].iter().any(|edge| edge.kind != ReviewRelationKind::SiblingPath);
            let has_in =
                in_edges[index].iter().any(|edge| edge.kind != ReviewRelationKind::SiblingPath);
            derive_role(node, has_out, has_in, test_targets.contains(&index))
        })
        .collect::<Vec<_>>();
    Ok(RelationGraph {
        nodes,
        relations,
        relations_truncated,
        out_edges,
        in_edges,
        roles,
        shared_symbols,
        evidence: evidence_by_edge,
        file_nodes,
        test_subject_directory_lookups,
    })
}
