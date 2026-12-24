use std::collections::{BTreeMap, BTreeSet};

use git_engine::syntax_facts::{SyntaxFacts, syntax_words};
use shared_types::{DiffHunk, DiffLineOrigin};

const MAX_FUNCTION_CONTEXT_BYTES: usize = 120;
const HUNK_HEADER_MARKER: &str = "@@";
const HUNK_HEADER_SEGMENTS: usize = 3;
const TEST_SUFFIXES: [&str; 3] = [".test", ".spec", ".stories"];
const CSHARP_TEST_SUFFIXES: [&str; 3] = [".Tests", "Tests", "Test"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HunkTokens {
    pub definitions: BTreeMap<String, Option<String>>,
    pub references: BTreeSet<String>,
    pub member_owners: BTreeMap<String, BTreeSet<Option<String>>>,
    pub import_specifiers: BTreeSet<(String, Vec<String>)>,
    pub script_imports: BTreeMap<String, String>,
    pub module_specifiers: BTreeSet<(String, Vec<String>)>,
    pub public_surface: bool,
    pub function_context: Option<String>,
    pub additions: u64,
    pub deletions: u64,
}

pub(crate) fn path_extension(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    let (_, extension) = name.rsplit_once('.')?;
    Some(extension)
}

pub(crate) fn path_stem(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    match name.rsplit_once('.') {
        Some((stem, _)) => Some(stem),
        None => Some(name),
    }
}

pub(crate) fn test_subject_stem(path: &str) -> Option<&str> {
    let stem = path_stem(path)?;
    let lower = stem.to_ascii_lowercase();
    for suffix in TEST_SUFFIXES {
        if lower.ends_with(suffix) {
            return stem.get(..stem.len() - suffix.len()).filter(|stem| !stem.is_empty());
        }
    }
    if path_extension(path).is_some_and(|extension| extension.eq_ignore_ascii_case("cs")) {
        for suffix in CSHARP_TEST_SUFFIXES {
            if let Some(subject) = stem.strip_suffix(suffix) {
                return (!subject.is_empty()).then_some(subject);
            }
        }
    }
    None
}

pub(crate) fn path_directory(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((directory, _)) => directory,
        None => "",
    }
}

pub(crate) fn function_context(header: &str) -> Option<String> {
    let context = header.splitn(HUNK_HEADER_SEGMENTS, HUNK_HEADER_MARKER).nth(2)?.trim();
    if context.is_empty() || context.chars().any(char::is_control) {
        return None;
    }
    let bounded = context
        .char_indices()
        .take_while(|(index, character)| index + character.len_utf8() <= MAX_FUNCTION_CONTEXT_BYTES)
        .map(|(_, character)| character)
        .collect::<String>();
    (!bounded.is_empty()).then_some(bounded)
}

pub(crate) fn tokenize_hunk(
    path: &str,
    hunk: &DiffHunk,
    facts: Option<&SyntaxFacts>,
) -> HunkTokens {
    let mut tokens =
        HunkTokens { function_context: function_context(&hunk.header), ..HunkTokens::default() };
    let mut added_lines = BTreeSet::new();
    for line in &hunk.lines {
        match line.origin {
            DiffLineOrigin::Addition => tokens.additions += 1,
            DiffLineOrigin::Deletion => {
                tokens.deletions += 1;
                continue;
            }
            DiffLineOrigin::Context => continue,
        }
        if let Some(number) = line.new_lineno {
            added_lines.insert(number);
        }
        if facts.is_none_or(|facts| facts.word_scan.is_some()) {
            tokens.references.extend(syntax_words(path, &line.content).map(str::to_owned));
        }
    }
    if let Some(facts) = facts {
        for name in facts.definitions.iter().filter(|name| added_lines.contains(&name.line)) {
            tokens.definitions.insert(name.name.clone(), name.owner.clone());
        }
        for name in facts.references.iter().filter(|name| added_lines.contains(&name.line)) {
            tokens.references.insert(name.name.clone());
        }
        for member in
            facts.member_references.iter().filter(|member| added_lines.contains(&member.line))
        {
            tokens
                .member_owners
                .entry(member.name.clone())
                .or_default()
                .insert(member.owner.clone());
        }
        tokens.public_surface = facts.public_lines.iter().any(|line| added_lines.contains(line));
        for import in &facts.imports {
            if added_lines.range(import.lines.clone()).next().is_none() {
                continue;
            }
            let target = if import.module_declaration {
                &mut tokens.module_specifiers
            } else {
                &mut tokens.import_specifiers
            };
            target.insert((import.specifier.clone(), import.module_scope.clone()));
        }
    } else if !git_engine::syntax_facts::syntax_facts_supported(path)
        && let Some(stem) =
            path_stem(path).filter(|stem| syntax_words(path, stem).any(|name| name == *stem))
        && tokens.references.remove(stem)
    {
        tokens.definitions.insert(stem.to_owned(), None);
    }
    tokens
}
