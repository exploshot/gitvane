use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::time::Instant;

use shared_errors::{CodeIndexSkip, Error, Result};
use tree_sitter::{Language, Node};

use crate::code_index::{name_node, symbol_kind};
use crate::structural_parse::{
    MAX_STRUCTURAL_BLOB_BYTES, MAX_STRUCTURAL_DEPTH, MAX_STRUCTURAL_NODES,
    MAX_STRUCTURAL_PARSE_DURATION, Parsed, StructuralLanguage, grammar_for, parse_tree,
    syntax_declined,
};

const MIN_NAME_BYTES: usize = 3;
const MAX_NAME_BYTES: usize = 128;
const MAX_LINE_WORDS: usize = 96;
const MAX_FACT_BYTES: usize = MAX_STRUCTURAL_NODES * MAX_NAME_BYTES;
const SCRIPT_OPEN: &str = "<script";
const SCRIPT_CLOSE: &str = "</script>";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxName {
    pub line: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxDefinition {
    pub line: u32,
    pub name: String,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxImport {
    pub lines: RangeInclusive<u32>,
    pub specifier: String,
    pub module_scope: Vec<String>,
    pub module_declaration: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyntaxFacts {
    pub definitions: Vec<SyntaxDefinition>,
    pub references: Vec<SyntaxName>,
    pub imports: Vec<SyntaxImport>,
    pub public_lines: BTreeSet<u32>,
    pub multiline_text: Vec<RangeInclusive<u32>>,
    pub unreadable_import_lines: BTreeSet<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FactsLanguage {
    Indexed(StructuralLanguage),
    Python,
    Go,
}

fn skipped(reason: CodeIndexSkip) -> Error {
    Error::CodeIndexSkipped { reason }
}

fn line_number(row: usize) -> Result<u32> {
    u32::try_from(row + 1).map_err(|_| skipped(CodeIndexSkip::TreeInconsistent))
}

fn text<'a>(node: Node<'_>, source: &'a str) -> Result<&'a str> {
    node.utf8_text(source.as_bytes()).map_err(|_| skipped(CodeIndexSkip::TreeInconsistent))
}

fn usable(name: &str) -> bool {
    (MIN_NAME_BYTES..=MAX_NAME_BYTES).contains(&name.len())
}

pub fn syntax_words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|name| usable(name) && !name.starts_with(|c: char| c.is_numeric()))
        .take(MAX_LINE_WORDS)
}

fn identifier(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "identifier"
            | "type_identifier"
            | "field_identifier"
            | "property_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
            | "shorthand_field_identifier"
            | "package_identifier"
    )
}

fn grammar(path: &str) -> Result<FactsLanguage> {
    let extension = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension)
        .filter(|extension| extension.len() <= 3)
        .ok_or_else(|| skipped(CodeIndexSkip::UnsupportedLanguage))?;
    match extension.to_ascii_lowercase().as_str() {
        "rs" => Ok(FactsLanguage::Indexed(StructuralLanguage::Rust)),
        "ts" | "mts" | "cts" | "vue" => Ok(FactsLanguage::Indexed(StructuralLanguage::TypeScript)),
        "tsx" | "js" | "jsx" | "mjs" | "cjs" => Ok(FactsLanguage::Indexed(StructuralLanguage::Tsx)),
        "py" | "pyi" | "pyw" => Ok(FactsLanguage::Python),
        "go" => Ok(FactsLanguage::Go),
        _ => Err(skipped(CodeIndexSkip::UnsupportedLanguage)),
    }
}

pub fn syntax_facts_supported(path: &str) -> bool {
    grammar(path).is_ok()
}

fn touches(lines: &[RangeInclusive<u32>], first: u32, last: u32) -> bool {
    let index = lines.partition_point(|range| *range.end() < first);
    lines.get(index).is_some_and(|range| *range.start() <= last)
}

struct Budget {
    started: Instant,
    visited: usize,
    allocated_bytes: usize,
}

impl Budget {
    fn reserve(&mut self, bytes: usize) -> Result<()> {
        self.allocated_bytes = self
            .allocated_bytes
            .checked_add(bytes)
            .filter(|total| *total <= MAX_FACT_BYTES)
            .ok_or_else(|| skipped(CodeIndexSkip::NodeBudget))?;
        Ok(())
    }

    fn copy(&mut self, name: &str) -> Result<String> {
        self.reserve(name.len())?;
        Ok(name.to_owned())
    }

    fn visit(&mut self, depth: usize, pending: usize) -> Result<()> {
        self.visited += 1;
        if depth > MAX_STRUCTURAL_DEPTH || self.visited + pending > MAX_STRUCTURAL_NODES {
            return Err(skipped(CodeIndexSkip::NodeBudget));
        }
        if self.started.elapsed() >= MAX_STRUCTURAL_PARSE_DURATION {
            return Err(skipped(CodeIndexSkip::ParseTimeout));
        }
        Ok(())
    }
}

fn ancestors<'tree>(node: Node<'tree>) -> impl Iterator<Item = Node<'tree>> {
    std::iter::successors(node.parent(), |parent| parent.parent()).take(MAX_STRUCTURAL_DEPTH)
}

fn module_scope(node: Node<'_>, source: &str, budget: &mut Budget) -> Result<Vec<String>> {
    let mut scope = ancestors(node)
        .filter(|parent| parent.kind() == "mod_item")
        .filter_map(|parent| parent.child_by_field_name("name"))
        .map(|name| budget.copy(text(name, source)?))
        .collect::<Result<Vec<_>>>()?;
    scope.reverse();
    Ok(scope)
}

fn definition(node: Node<'_>, language: FactsLanguage) -> Option<Node<'_>> {
    match language {
        FactsLanguage::Indexed(language) => {
            if matches!(
                node.kind(),
                "const_item" | "static_item" | "variable_declarator" | "let_declaration"
            ) && ancestors(node).any(|p| matches!(p.kind(), "block" | "statement_block"))
            {
                return None;
            }
            if let Some(kind) = symbol_kind(language, node) {
                return name_node(node, kind);
            }
            match node.kind() {
                "let_declaration" => node.child_by_field_name("pattern"),
                "variable_declarator" | "enum_variant" | "enum_assignment" => {
                    node.child_by_field_name("name")
                }
                "property_identifier" if node.parent().is_some_and(|p| p.kind() == "enum_body") => {
                    Some(node)
                }
                _ => None,
            }
        }
        FactsLanguage::Python => matches!(node.kind(), "function_definition" | "class_definition")
            .then(|| node.child_by_field_name("name"))
            .flatten(),
        FactsLanguage::Go => {
            if node.kind() == "identifier"
                && node.parent().is_some_and(|parent| parent.kind() == "const_spec")
            {
                let parent = node.parent()?;
                if parent
                    .children_by_field_name("name", &mut parent.walk())
                    .any(|name| name == node)
                    && !ancestors(node).any(|p| p.kind() == "block")
                {
                    return Some(node);
                }
            }
            if ancestors(node).any(|p| p.kind() == "block") {
                return None;
            }
            matches!(
                node.kind(),
                "function_declaration" | "method_declaration" | "type_spec" | "type_alias"
            )
            .then(|| node.child_by_field_name("name"))
            .flatten()
        }
    }
}

fn rust_imports(
    node: Node<'_>,
    source: &str,
    range: RangeInclusive<u32>,
    depth: usize,
    budget: &mut Budget,
) -> Result<Vec<SyntaxImport>> {
    let scope = module_scope(node, source, budget)?;
    let argument = node
        .child_by_field_name("argument")
        .ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
    let mut pending = vec![(argument, String::new(), depth + 1)];
    let mut imports = Vec::new();
    while let Some((node, prefix, depth)) = pending.pop() {
        budget.visit(depth, pending.len() + node.child_count() as usize)?;
        match node.kind() {
            "scoped_use_list" => {
                let mut prefix = prefix;
                if let Some(path) = node.child_by_field_name("path") {
                    let path = rust_path(path, source, depth + 1, budget)?;
                    budget.reserve(path.len())?;
                    prefix.push_str(&path);
                }
                prefix.push_str("::");
                let list = node
                    .child_by_field_name("list")
                    .ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
                pending.push((list, prefix, depth + 1));
            }
            "use_list" => {
                let mut cursor = node.walk();
                for child in node
                    .named_children(&mut cursor)
                    .filter(|child| !child.kind().contains("comment"))
                {
                    pending.push((child, budget.copy(&prefix)?, depth + 1));
                }
            }
            "use_as_clause" => {
                let path = node
                    .child_by_field_name("path")
                    .ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
                pending.push((path, prefix, depth + 1));
            }
            _ => {
                let suffix = rust_path(node, source, depth, budget)?;
                budget.reserve(
                    prefix.len() + suffix.len() + scope.iter().map(String::len).sum::<usize>(),
                )?;
                let specifier = if suffix == "self" && !prefix.is_empty() {
                    prefix.trim_end_matches("::").to_owned()
                } else {
                    format!("{prefix}{suffix}")
                };
                imports.push(SyntaxImport {
                    lines: range.clone(),
                    specifier,
                    module_scope: scope.clone(),
                    module_declaration: false,
                });
            }
        }
    }
    Ok(imports)
}

fn rust_path(node: Node<'_>, source: &str, depth: usize, budget: &mut Budget) -> Result<String> {
    let mut pending = vec![(node, depth)];
    let mut path = String::new();
    while let Some((node, depth)) = pending.pop() {
        budget.visit(depth, pending.len() + node.child_count() as usize)?;
        if node.kind().contains("comment") {
            continue;
        }
        if node.child_count() == 0 {
            let raw = text(node, source)?;
            budget.reserve(raw.len())?;
            path.push_str(raw);
        }
        for index in (0..node.child_count()).rev() {
            let child =
                node.child(index).ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
            pending.push((child, depth + 1));
        }
    }
    Ok(path)
}

fn script_import(node: Node<'_>, source: &str) -> Result<Option<String>> {
    let literal =
        if matches!(node.kind(), "import_statement" | "export_statement" | "import_require_clause")
        {
            node.child_by_field_name("source")
        } else if node.kind() == "call_expression" {
            match node.child_by_field_name("function") {
                Some(function) if matches!(text(function, source)?, "require" | "import") => {
                    if let Some(arguments) = node.child_by_field_name("arguments") {
                        let mut cursor = arguments.walk();
                        let mut values = arguments
                            .named_children(&mut cursor)
                            .filter(|child| !child.kind().contains("comment"));
                        let first = values.next();
                        if values.next().is_none() { first } else { None }
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        };
    let Some(literal) = literal.filter(|n| n.kind() == "string" && !n.has_error()) else {
        return Ok(None);
    };
    let raw = text(literal, source)?;
    if raw.len() < 2 {
        return Ok(None);
    }
    let value = &raw[1..raw.len() - 1];
    if value.contains('\\') || value.chars().any(char::is_control) {
        return Ok(None);
    }
    Ok(Some(value.to_owned()))
}

fn walk(
    source: &str,
    language: FactsLanguage,
    changed: &[RangeInclusive<u32>],
    offset: usize,
    budget: &mut Budget,
    facts: &mut SyntaxFacts,
) -> Result<()> {
    let grammar: Language = match language {
        FactsLanguage::Indexed(language) => grammar_for(language),
        FactsLanguage::Python => tree_sitter_python::LANGUAGE.into(),
        FactsLanguage::Go => tree_sitter_go::LANGUAGE.into(),
    };
    let tree = match parse_tree(grammar, source.as_bytes(), &|| {
        budget.started.elapsed() >= MAX_STRUCTURAL_PARSE_DURATION
    })? {
        Parsed::Tree { tree, .. } => tree,
        Parsed::Declined(crate::structural_parse::StructuralDeclineReason::Cancelled) => {
            return Err(skipped(CodeIndexSkip::ParseTimeout));
        }
        Parsed::Declined(reason) => return Err(syntax_declined(reason, source.len())),
    };
    let rust = language == FactsLanguage::Indexed(StructuralLanguage::Rust);
    let script = matches!(
        language,
        FactsLanguage::Indexed(StructuralLanguage::TypeScript | StructuralLanguage::Tsx)
    );
    let mut pending = vec![(tree.root_node(), 0, false)];
    while let Some((node, depth, broken)) = pending.pop() {
        budget.visit(depth, pending.len() + node.child_count() as usize)?;
        let first = line_number(offset + node.start_position().row)?;
        let last = line_number(offset + node.end_position().row)?;
        if !touches(changed, first, last) {
            continue;
        }
        let broken = broken || node.is_error() || node.is_missing();
        let range = first..=last;
        if node.kind().contains("comment") {
            continue;
        }
        if matches!(
            node.kind(),
            "template_string"
                | "raw_string_literal"
                | "string"
                | "string_literal"
                | "interpreted_string_literal"
        ) && first < last
        {
            facts.multiline_text.push(range.clone());
        }
        if rust && node.kind() == "use_declaration" {
            if node.has_error() || broken {
                facts.unreadable_import_lines.insert(first);
            } else {
                facts.imports.extend(rust_imports(node, source, range.clone(), depth, budget)?);
            }
        }
        if rust && node.is_error() && text(node, source)?.trim_start().starts_with("use ") {
            facts.unreadable_import_lines.insert(first);
        }
        if !broken {
            if let Some(name) =
                definition(node, language).filter(|n| identifier(*n) && !n.has_error())
            {
                let name_text = text(name, source)?;
                let line = line_number(offset + name.start_position().row)?;
                if usable(name_text) && touches(changed, line, line) {
                    let owner = if matches!(
                        node.kind(),
                        "enum_variant" | "enum_assignment" | "property_identifier" | "const_item"
                    ) {
                        ancestors(node)
                            .find(|p| {
                                matches!(
                                    p.kind(),
                                    "enum_item" | "enum_declaration" | "impl_item" | "trait_item"
                                )
                            })
                            .and_then(|p| {
                                p.child_by_field_name(if p.kind() == "impl_item" {
                                    "type"
                                } else {
                                    "name"
                                })
                            })
                            .map(|n| budget.copy(text(n, source)?))
                            .transpose()?
                    } else {
                        None
                    };
                    facts.definitions.push(SyntaxDefinition {
                        line,
                        name: budget.copy(name_text)?,
                        owner,
                    });
                }
            }
            if rust
                && node.kind() == "mod_item"
                && node.child_by_field_name("body").is_none()
                && let Some(name) = node.child_by_field_name("name")
            {
                facts.imports.push(SyntaxImport {
                    lines: range.clone(),
                    specifier: budget.copy(text(name, source)?)?,
                    module_scope: module_scope(node, source, budget)?,
                    module_declaration: true,
                });
            }
            if script && let Some(specifier) = script_import(node, source)? {
                budget.reserve(specifier.len())?;
                facts.imports.push(SyntaxImport {
                    lines: range,
                    specifier,
                    module_scope: Vec::new(),
                    module_declaration: false,
                });
            }
        }
        if (rust && node.kind() == "visibility_modifier")
            || (script && node.kind() == "export_statement")
        {
            facts.public_lines.insert(first);
        }
        if identifier(node) && usable(text(node, source)?) && touches(changed, first, first) {
            facts
                .references
                .push(SyntaxName { line: first, name: budget.copy(text(node, source)?)? });
        }
        if matches!(
            node.kind(),
            "string_literal" | "raw_string_literal" | "interpreted_string_literal"
        ) {
            continue;
        }
        for index in (0..node.child_count()).rev() {
            let child =
                node.child(index).ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
            let first = line_number(offset + child.start_position().row)?;
            let last = line_number(offset + child.end_position().row)?;
            if touches(changed, first, last) {
                pending.push((child, depth + 1, broken));
            }
        }
    }
    Ok(())
}

fn word_names(
    source: &str,
    offset: usize,
    changed: &[RangeInclusive<u32>],
    facts: &mut SyntaxFacts,
    budget: &mut Budget,
) -> Result<()> {
    for (row, line) in source.split('\n').enumerate() {
        budget.visit(0, 0)?;
        let number = line_number(offset + row)?;
        if !touches(changed, number, number) {
            continue;
        }
        for name in syntax_words(line) {
            budget.visit(0, 0)?;
            facts.references.push(SyntaxName { line: number, name: budget.copy(name)? });
        }
    }
    Ok(())
}

fn tag_end(source: &str) -> Option<usize> {
    let mut quote = None;
    for (index, c) in source.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '\'' | '"') => quote = Some(c),
            None if c == '>' => return Some(index + 1),
            None => {}
        }
    }
    None
}

fn tsx_attribute(mut attributes: &str) -> bool {
    while !attributes.is_empty() {
        attributes = attributes.trim_start();
        let end = attributes.find(|c: char| c.is_whitespace() || matches!(c, '=' | '>'));
        let Some(end) = end else {
            return false;
        };
        let name = &attributes[..end];
        attributes = attributes[end..].trim_start();
        let Some(rest) = attributes.strip_prefix('=') else {
            if attributes.starts_with('>') {
                return false;
            }
            continue;
        };
        attributes = rest.trim_start();
        let (value, rest) = if attributes.starts_with(['\'', '"']) {
            let quote = attributes.as_bytes()[0] as char;
            let Some(end) = attributes[1..].find(quote) else {
                return false;
            };
            (&attributes[1..end + 1], &attributes[end + 2..])
        } else {
            let Some(end) = attributes.find(|c: char| c.is_whitespace() || c == '>') else {
                return false;
            };
            (&attributes[..end], &attributes[end..])
        };
        if name == "lang" {
            return matches!(value, "tsx" | "jsx");
        }
        attributes = rest;
    }
    false
}

pub fn syntax_facts(
    path: &str,
    source: &str,
    lines: &[RangeInclusive<u32>],
) -> Result<SyntaxFacts> {
    let mut budget = Budget { started: Instant::now(), visited: 0, allocated_bytes: 0 };
    if source.len() > MAX_STRUCTURAL_BLOB_BYTES {
        return Err(skipped(CodeIndexSkip::Oversize {
            bytes: source.len(),
            limit: MAX_STRUCTURAL_BLOB_BYTES,
        }));
    }
    if source.contains('\0') {
        return Err(skipped(CodeIndexSkip::Binary));
    }
    let language = grammar(path)?;
    if lines.len() > MAX_STRUCTURAL_BLOB_BYTES {
        return Err(skipped(CodeIndexSkip::NodeBudget));
    }
    let mut sorted = lines.to_vec();
    sorted.sort_by_key(|range| *range.start());
    let mut merged: Vec<RangeInclusive<u32>> = Vec::new();
    for range in sorted {
        if range.is_empty() || *range.start() == 0 {
            return Err(skipped(CodeIndexSkip::TreeInconsistent));
        }
        if let Some(last) = merged.last_mut()
            && *range.start() <= last.end().saturating_add(1)
        {
            *last = *last.start()..=(*last.end()).max(*range.end());
        } else {
            merged.push(range);
        }
    }
    let lines = merged.as_slice();
    let mut facts = SyntaxFacts::default();
    if path.to_ascii_lowercase().ends_with(".vue") {
        let mut position = 0;
        let mut row = 0;
        while let Some(start) = source[position..].find('<') {
            budget.visit(0, 0)?;
            let start = position + start;
            let tag = &source[start..];
            if !tag.starts_with(SCRIPT_OPEN)
                || !source
                    .as_bytes()
                    .get(start + SCRIPT_OPEN.len())
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
            {
                let end = if tag.starts_with("<!--") {
                    tag.find("-->").map(|end| start + end + "-->".len())
                } else if tag.starts_with("<style")
                    && tag
                        .as_bytes()
                        .get("<style".len())
                        .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>')
                {
                    tag_end(tag).and_then(|open_end| {
                        tag[open_end..]
                            .find("</style>")
                            .map(|close| start + open_end + close + "</style>".len())
                    })
                } else if tag
                    .as_bytes()
                    .get(1)
                    .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/')
                {
                    tag_end(tag).map(|end| start + end)
                } else {
                    Some(start + 1)
                };
                let Some(end) = end else {
                    break;
                };
                word_names(&source[position..end], row, lines, &mut facts, &mut budget)?;
                row += source[position..end].bytes().filter(|b| *b == b'\n').count();
                position = end;
                continue;
            }
            let open_end = start
                + tag_end(&source[start..])
                    .ok_or_else(|| skipped(CodeIndexSkip::MalformedSyntax))?;
            let close = open_end
                + source[open_end..]
                    .find(SCRIPT_CLOSE)
                    .ok_or_else(|| skipped(CodeIndexSkip::MalformedSyntax))?;
            word_names(&source[position..start], row, lines, &mut facts, &mut budget)?;
            row += source[position..open_end].bytes().filter(|b| *b == b'\n').count();
            let tsx = tsx_attribute(&source[start + SCRIPT_OPEN.len()..open_end]);
            let language = FactsLanguage::Indexed(if tsx {
                StructuralLanguage::Tsx
            } else {
                StructuralLanguage::TypeScript
            });
            walk(&source[open_end..close], language, lines, row, &mut budget, &mut facts)?;
            row += source[open_end..close + SCRIPT_CLOSE.len()]
                .bytes()
                .filter(|b| *b == b'\n')
                .count();
            position = close + SCRIPT_CLOSE.len();
        }
        word_names(&source[position..], row, lines, &mut facts, &mut budget)?;
    } else {
        walk(source, language, lines, 0, &mut budget, &mut facts)?;
    }
    budget.visit(0, 0)?;
    let definitions: BTreeSet<_> =
        facts.definitions.iter().map(|name| (name.line, name.name.as_str())).collect();
    facts.references.retain(|name| !definitions.contains(&(name.line, name.name.as_str())));
    budget.visit(0, 0)?;
    Ok(facts)
}
