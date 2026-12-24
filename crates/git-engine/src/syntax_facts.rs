use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Range, RangeInclusive};
use std::time::{Duration, Instant};

use shared_errors::{CodeIndexSkip, Error, Result};
use tree_sitter::{Language, Node};

use crate::code_index::{name_node, symbol_kind};
use crate::structural_parse::{
    MAX_STRUCTURAL_BLOB_BYTES, MAX_STRUCTURAL_DEPTH, MAX_STRUCTURAL_NODES,
    MAX_STRUCTURAL_PARSE_DURATION, Parsed, StructuralLanguage, grammar_for, parse_tree,
    syntax_children,
};

const MIN_NAME_BYTES: usize = 3;
const MAX_NAME_BYTES: usize = 128;
const MAX_LINE_WORDS: usize = 96;
const MAX_SYNTAX_FACT_BYTES: usize = 32 * 1024 * 1024;
const MAX_SYNTAX_DURATION: Duration = Duration::from_secs(20);

#[derive(Default)]
pub struct SyntaxBudget {
    pub source_bytes: usize,
    allocated_bytes: usize,
    elapsed: Duration,
}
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
    pub member_references: Vec<SyntaxDefinition>,
    pub imports: Vec<SyntaxImport>,
    pub public_lines: BTreeSet<u32>,
    pub multiline_text: Vec<RangeInclusive<u32>>,
    pub unreadable_import_lines: BTreeSet<u32>,
    pub word_scan: Option<CodeIndexSkip>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FactsLanguage {
    Indexed(StructuralLanguage),
    Python,
    Go,
    CSharp,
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

#[rustfmt::skip]
const RESERVED_WORDS: &[&str] = &[
    "and", "any", "assert", "await", "bool", "boolean", "box", "break", "case", "catch", "char",
    "class", "const", "continue", "crate", "def", "default", "dyn", "else", "enum", "export",
    "extends", "extern", "f32", "f64", "false", "finally", "for", "func", "function", "i16", "i32",
    "i64", "impl", "implements", "import", "interface", "let", "loop", "match", "move", "mut",
    "never", "not", "null", "number", "object", "panic", "pub", "readonly", "ref", "return",
    "self", "static", "str", "string", "struct", "super", "switch", "throw", "trait", "true",
    "try", "type", "u16", "u32", "u64", "undefined", "unsafe", "usize", "var", "void", "where",
    "while",
];

pub fn syntax_words<'a>(path: &str, line: &'a str) -> impl Iterator<Item = &'a str> {
    let language = grammar(path);
    let script = matches!(
        language,
        Ok(FactsLanguage::Indexed(StructuralLanguage::TypeScript | StructuralLanguage::Tsx))
    );
    let single = script || matches!(language, Ok(FactsLanguage::Python | FactsLanguage::Go));
    let mut quote = None;
    let mut escaped = false;
    line.split(move |c: char| {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == delimiter {
                quote = None;
            }
            return true;
        }
        if c == '"' || (single && c == '\'') || (script && c == '`') {
            quote = Some(c);
        }
        !c.is_alphanumeric() && c != '_'
    })
    .filter(|name| usable(name) && !RESERVED_WORDS.contains(name))
    .filter(|name| !name.starts_with(|c: char| c.is_numeric()))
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
        "cs" => Ok(FactsLanguage::CSharp),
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

struct Budget<'a> {
    deadline: Instant,
    review: &'a mut SyntaxBudget,
    visited: [usize; 2],
    declarations: bool,
}

impl Budget<'_> {
    fn reserve(&mut self, bytes: usize) -> Result<()> {
        if bytes > MAX_SYNTAX_FACT_BYTES - self.review.allocated_bytes {
            return Err(skipped(CodeIndexSkip::NodeBudget));
        }
        self.review.allocated_bytes += bytes;
        Ok(())
    }

    fn copy(&mut self, name: &str) -> Result<String> {
        self.reserve(name.len())?;
        Ok(name.to_owned())
    }

    fn check(&self, depth: usize, pending: usize) -> Result<()> {
        if depth > MAX_STRUCTURAL_DEPTH
            || self.visited[usize::from(self.declarations)] + pending > MAX_STRUCTURAL_NODES
        {
            return Err(skipped(CodeIndexSkip::NodeBudget));
        }
        if Instant::now() >= self.deadline {
            return Err(skipped(CodeIndexSkip::ParseTimeout));
        }
        Ok(())
    }

    fn visit(&mut self, depth: usize, pending: usize) -> Result<()> {
        self.visited[usize::from(self.declarations)] += 1;
        self.check(depth, pending)
    }
}

fn module_scope(scope: &[(usize, &str)], budget: &mut Budget) -> Result<Vec<String>> {
    scope.iter().map(|(_, name)| budget.copy(name)).collect()
}

fn definition<'tree>(
    node: Node<'tree>,
    language: FactsLanguage,
    in_block: bool,
    parent: &str,
    field: Option<&str>,
) -> Option<Node<'tree>> {
    match language {
        FactsLanguage::Indexed(language) => {
            if in_block
                && matches!(node.kind(), "const_item" | "static_item" | "variable_declarator")
            {
                return None;
            }
            let name = match node.kind() {
                "function_signature_item"
                | "associated_type"
                | "function_signature"
                | "generator_function_declaration"
                | "variable_declarator"
                | "enum_variant"
                | "enum_assignment" => node.child_by_field_name("name"),
                "public_field_definition" => {
                    node.child_by_field_name("value").filter(|n| n.kind() == "arrow_function")?;
                    node.child_by_field_name("name")
                }
                "property_identifier" if parent == "enum_body" => Some(node),
                "expression_statement" => {
                    let assignment =
                        node.named_child(0).filter(|n| n.kind() == "assignment_expression")?;
                    assignment
                        .child_by_field_name("right")
                        .filter(|n| n.kind() == "arrow_function")?;
                    let left = assignment
                        .child_by_field_name("left")
                        .filter(|n| n.kind() == "member_expression")?;
                    left.child_by_field_name("object").filter(|n| n.kind() == "identifier")?;
                    left.child_by_field_name("property")
                }
                _ => symbol_kind(language, node).and_then(|kind| name_node(node, kind)),
            }?;
            if name.kind() == "generic_type" {
                name.child_by_field_name("type")
            } else {
                Some(name)
            }
        }
        FactsLanguage::Python => matches!(node.kind(), "function_definition" | "class_definition")
            .then(|| node.child_by_field_name("name"))
            .flatten(),
        FactsLanguage::Go if !in_block => match node.kind() {
            "identifier" if parent == "const_spec" && field == Some("name") => Some(node),
            "function_declaration" | "method_declaration" | "type_spec" | "type_alias" => {
                node.child_by_field_name("name")
            }
            _ => None,
        },
        FactsLanguage::Go | FactsLanguage::CSharp => None,
    }
}

fn csharp_type(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "record_declaration"
            | "struct_declaration"
            | "interface_declaration"
            | "enum_declaration"
    )
}

struct ReceiverBinding<'a> {
    owner: Option<&'a str>,
    scope: Range<usize>,
    class_member: bool,
}

type ReceiverBindings<'a> = BTreeMap<&'a str, Vec<ReceiverBinding<'a>>>;

fn receiver_bindings<'a>(
    root: Node<'_>,
    source: &'a str,
    budget: &mut Budget,
) -> Result<ReceiverBindings<'a>> {
    let mut bindings: ReceiverBindings<'a> = BTreeMap::new();
    let mut pending = vec![(root, 0, root.byte_range())];
    while let Some((node, depth, mut scope)) = pending.pop() {
        budget.visit(depth, pending.len())?;
        if node.is_error() || node.is_missing() || node.kind().contains("comment") {
            continue;
        }
        if csharp_type(node.kind())
            || matches!(
                node.kind(),
                "class"
                    | "method_declaration"
                    | "constructor_declaration"
                    | "local_function_statement"
                    | "method_definition"
                    | "function_declaration"
                    | "function_expression"
                    | "arrow_function"
                    | "lambda_expression"
                    | "block"
                    | "statement_block"
            )
        {
            scope = node.byte_range();
        }
        if matches!(
            node.kind(),
            "variable_declarator"
                | "property_declaration"
                | "parameter"
                | "public_field_definition"
                | "required_parameter"
                | "optional_parameter"
        ) && let Some(name) = node
            .child_by_field_name("name")
            .or_else(|| node.child_by_field_name("pattern"))
            .filter(|name| identifier(*name) && !name.has_error())
        {
            let name = text(name, source)?;
            let declared = node.child_by_field_name("type").or_else(|| {
                node.parent()
                    .filter(|parent| parent.kind() == "variable_declaration")
                    .and_then(|parent| parent.child_by_field_name("type"))
            });
            let declared = declared.and_then(|declared| {
                if declared.kind() == "type_annotation" {
                    declared.named_child(0)
                } else {
                    Some(declared)
                }
            });
            let inferred = if declared.is_none_or(|declared| declared.kind() == "implicit_type") {
                let value = node.child_by_field_name("value").or_else(|| {
                    syntax_children(node)
                        .map(|(child, _)| child)
                        .find(|child| child.kind() == "object_creation_expression")
                });
                value.and_then(|value| match value.kind() {
                    "object_creation_expression" => value.child_by_field_name("type"),
                    "new_expression" => value.child_by_field_name("constructor"),
                    _ => None,
                })
            } else {
                declared
            };
            let owner = inferred
                .filter(|owner| identifier(*owner) && !owner.has_error())
                .map(|owner| text(owner, source))
                .transpose()?;
            let class_member =
                matches!(node.kind(), "property_declaration" | "public_field_definition")
                    || node
                        .parent()
                        .and_then(|parent| parent.parent())
                        .is_some_and(|parent| parent.kind() == "field_declaration");
            budget.reserve(std::mem::size_of::<ReceiverBinding<'_>>() + name.len())?;
            bindings.entry(name).or_default().push(ReceiverBinding {
                owner,
                scope: scope.clone(),
                class_member,
            });
        }
        for (child, _) in syntax_children(node) {
            budget.check(depth + 1, pending.len())?;
            if child.is_named() {
                pending.push((child, depth + 1, scope.clone()));
            }
        }
    }
    Ok(bindings)
}

fn member_reference(
    node: Node<'_>,
    source: &str,
    offset: usize,
    bindings: &ReceiverBindings<'_>,
    budget: &mut Budget,
) -> Result<Option<SyntaxDefinition>> {
    let (receiver, member) = match node.kind() {
        "member_access_expression" => {
            (node.child_by_field_name("expression"), node.child_by_field_name("name"))
        }
        "member_expression" => {
            (node.child_by_field_name("object"), node.child_by_field_name("property"))
        }
        _ => return Ok(None),
    };
    let (Some(mut receiver), Some(member)) = (receiver, member) else {
        return Ok(None);
    };
    let field_receiver =
        matches!(receiver.kind(), "member_access_expression" | "member_expression");
    if field_receiver {
        let object = receiver
            .child_by_field_name("expression")
            .or_else(|| receiver.child_by_field_name("object"));
        let Some(object) = object else {
            return Ok(None);
        };
        if text(object, source)? != "this" {
            return Ok(None);
        }
        let Some(field) = receiver
            .child_by_field_name("name")
            .or_else(|| receiver.child_by_field_name("property"))
        else {
            return Ok(None);
        };
        receiver = field;
    }
    if !identifier(receiver) || !identifier(member) || node.has_error() {
        return Ok(None);
    }
    let name = text(receiver, source)?;
    let mut nearest: Option<&ReceiverBinding<'_>> = None;
    let mut ambiguous = false;
    if let Some(candidates) = bindings.get(name) {
        for binding in candidates {
            budget.visit(0, 0)?;
            if !binding.scope.contains(&node.start_byte())
                || (field_receiver && !binding.class_member)
            {
                continue;
            }
            match nearest {
                Some(previous) if previous.scope.len() < binding.scope.len() => {}
                Some(previous) if previous.scope == binding.scope => ambiguous = true,
                _ => {
                    nearest = Some(binding);
                    ambiguous = false;
                }
            }
        }
    }
    let owner = if ambiguous {
        None
    } else if let Some(binding) = nearest {
        binding.owner
    } else if !field_receiver && !bindings.contains_key(name) {
        Some(name)
    } else {
        None
    };
    budget.reserve(std::mem::size_of::<SyntaxDefinition>())?;
    Ok(Some(SyntaxDefinition {
        line: line_number(offset + member.start_position().row)?,
        name: budget.copy(text(member, source)?)?,
        owner: owner.map(|owner| budget.copy(owner)).transpose()?,
    }))
}

fn csharp_definition<'tree>(
    node: Node<'tree>,
    source: &str,
    budget: &mut Budget,
) -> Result<Option<Node<'tree>>> {
    if node.kind() == "variable_declarator" {
        let Some(field) = node
            .parent()
            .and_then(|parent| parent.parent())
            .filter(|parent| parent.kind() == "field_declaration")
        else {
            return Ok(None);
        };
        let mut constant = false;
        let mut static_field = false;
        let mut readonly = false;
        for (child, _) in syntax_children(field) {
            budget.visit(0, 0)?;
            if child.kind() == "modifier" {
                match text(child, source)? {
                    "const" => constant = true,
                    "static" => static_field = true,
                    "readonly" => readonly = true,
                    _ => {}
                }
            }
        }
        if !constant && !(static_field && readonly) {
            return Ok(None);
        }
    } else if !csharp_type(node.kind())
        && !matches!(
            node.kind(),
            "enum_member_declaration"
                | "delegate_declaration"
                | "method_declaration"
                | "property_declaration"
        )
    {
        return Ok(None);
    }
    Ok(node.child_by_field_name("name"))
}

fn rust_imports(
    node: Node<'_>,
    source: &str,
    range: RangeInclusive<u32>,
    scope: &[(usize, &str)],
    depth: usize,
    budget: &mut Budget,
) -> Result<Vec<SyntaxImport>> {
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
                    prefix.push_str(&rust_path(path, source, depth + 1, budget)?);
                }
                prefix.push_str("::");
                let list = node
                    .child_by_field_name("list")
                    .ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
                pending.push((list, prefix, depth + 1));
            }
            "use_list" => {
                for (child, _) in syntax_children(node) {
                    budget.check(depth + 1, pending.len())?;
                    if child.is_named() && !child.kind().contains("comment") {
                        pending.push((child, budget.copy(&prefix)?, depth + 1));
                    }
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
                budget.reserve(prefix.len() + suffix.len())?;
                let specifier = if suffix == "self" && !prefix.is_empty() {
                    prefix.trim_end_matches("::").to_owned()
                } else {
                    format!("{prefix}{suffix}")
                };
                imports.push(SyntaxImport {
                    lines: range.clone(),
                    specifier,
                    module_scope: module_scope(scope, budget)?,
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
            if raw.len() > MAX_NAME_BYTES {
                return Err(skipped(CodeIndexSkip::NodeBudget));
            }
            budget.reserve(raw.len())?;
            path.push_str(raw);
        }
        let start = pending.len();
        for (child, _) in syntax_children(node) {
            budget.check(depth + 1, pending.len())?;
            pending.push((child, depth + 1));
        }
        pending[start..].reverse();
    }
    Ok(path)
}

fn script_import(node: Node<'_>, source: &str, budget: &mut Budget) -> Result<Option<String>> {
    let literal = match node.kind() {
        "import_statement" | "export_statement" | "import_require_clause" => {
            node.child_by_field_name("source")
        }
        "call_expression" => {
            let Some(function) = node.child_by_field_name("function") else {
                return Ok(None);
            };
            if !matches!(function.kind(), "identifier" | "import")
                || !matches!(text(function, source)?, "require" | "import")
            {
                return Ok(None);
            }
            let Some(arguments) = node.child_by_field_name("arguments") else {
                return Ok(None);
            };
            let mut first = None;
            for (child, _) in syntax_children(arguments) {
                budget.visit(0, 0)?;
                if child.is_named()
                    && !child.kind().contains("comment")
                    && first.replace(child).is_some()
                {
                    return Ok(None);
                }
            }
            first
        }
        _ => None,
    };
    let Some(literal) = literal.filter(|n| n.kind() == "string" && !n.has_error()) else {
        return Ok(None);
    };
    let raw = text(literal, source)?;
    let value = &raw[1..raw.len() - 1];
    if value.contains('\\')
        || value.chars().any(char::is_control)
        || value.split('/').any(|segment| segment.len() > MAX_NAME_BYTES)
    {
        return Ok(None);
    }
    Ok(Some(budget.copy(value)?))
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
        FactsLanguage::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
    };
    let tree = match parse_tree(grammar, source.as_bytes(), &|| Instant::now() >= budget.deadline)?
    {
        Parsed::Tree { tree, .. } => tree,
        Parsed::Declined(_) => return Err(skipped(CodeIndexSkip::ParseTimeout)),
    };
    let rust = language == FactsLanguage::Indexed(StructuralLanguage::Rust);
    let script = matches!(
        language,
        FactsLanguage::Indexed(StructuralLanguage::TypeScript | StructuralLanguage::Tsx)
    );
    let bindings = if language == FactsLanguage::CSharp || script {
        receiver_bindings(tree.root_node(), source, budget)?
    } else {
        BTreeMap::new()
    };
    for declarations in [true, false] {
        budget.declarations = declarations;
        let mut scope = Vec::new();
        let mut owners: Vec<(usize, &str)> = Vec::new();
        let mut pending = vec![(tree.root_node(), 0, false, false, "", None)];
        while let Some((node, depth, broken, in_block, parent, field)) = pending.pop() {
            scope.truncate(scope.partition_point(|(level, _)| *level < depth));
            owners.truncate(owners.partition_point(|(level, _)| *level < depth));
            let first = line_number(offset + node.start_position().row)?;
            let last = line_number(offset + node.end_position().row)?;
            if !touches(changed, first, last) {
                continue;
            }
            budget.visit(depth, pending.len())?;
            let broken = broken || node.is_error() || node.is_missing();
            let range = first..=last;
            if node.kind().contains("comment")
                || (language == FactsLanguage::CSharp && node.kind() == "using_directive")
            {
                continue;
            }
            if !declarations
                && matches!(
                    node.kind(),
                    "template_string"
                        | "raw_string_literal"
                        | "string"
                        | "string_literal"
                        | "interpreted_string_literal"
                        | "verbatim_string_literal"
                        | "interpolated_string_expression"
                )
                && first < last
            {
                facts.multiline_text.push(range.clone());
            }
            if declarations {
                if rust && node.kind() == "use_declaration" {
                    if node.has_error() || broken {
                        facts.unreadable_import_lines.insert(first);
                    } else {
                        facts.imports.extend(rust_imports(
                            node,
                            source,
                            range.clone(),
                            &scope,
                            depth,
                            budget,
                        )?);
                    }
                }
                if rust && node.is_error() && text(node, source)?.trim_start().starts_with("use ") {
                    facts.unreadable_import_lines.insert(first);
                }
                if !broken {
                    let name = if language == FactsLanguage::CSharp {
                        csharp_definition(node, source, budget)?
                    } else {
                        definition(node, language, in_block, parent, field)
                    };
                    if let Some(name) = name.filter(|n| identifier(*n) && !n.has_error()) {
                        let name_text = text(name, source)?;
                        let line = changed
                            .get(changed.partition_point(|range| *range.end() < first))
                            .map(|range| (*range.start()).max(first))
                            .ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
                        if usable(name_text) {
                            let owner = if (language == FactsLanguage::CSharp
                                && matches!(
                                    node.kind(),
                                    "enum_member_declaration"
                                        | "variable_declarator"
                                        | "method_declaration"
                                ))
                                || (script && node.kind() == "method_definition")
                            {
                                owners.last().map(|(_, owner)| budget.copy(owner)).transpose()?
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
                            module_scope: module_scope(&scope, budget)?,
                            module_declaration: true,
                        });
                    }
                }
                if (rust && node.kind() == "visibility_modifier")
                    || (script && node.kind() == "export_statement")
                    || (language == FactsLanguage::CSharp
                        && node.kind() == "modifier"
                        && text(node, source)? == "public")
                {
                    facts.public_lines.insert(first);
                }
            }
            if script
                && !broken
                && declarations != (node.kind() == "call_expression")
                && let Some(specifier) = script_import(node, source, budget)?
            {
                facts.imports.push(SyntaxImport {
                    lines: range,
                    specifier,
                    module_scope: Vec::new(),
                    module_declaration: false,
                });
            }
            if !declarations && identifier(node) && touches(changed, first, first) {
                let name = text(node, source)?;
                if usable(name) {
                    facts.references.push(SyntaxName { line: first, name: budget.copy(name)? });
                }
            }
            if !declarations
                && !broken
                && (language == FactsLanguage::CSharp || script)
                && let Some(member) = member_reference(node, source, offset, &bindings, budget)?
                && touches(changed, member.line, member.line)
            {
                facts.member_references.push(member);
            }
            if matches!(
                node.kind(),
                "string_literal"
                    | "raw_string_literal"
                    | "interpreted_string_literal"
                    | "verbatim_string_literal"
            ) {
                continue;
            }
            if declarations
                && matches!(node.kind(), "expression_statement" | "arguments" | "type_arguments")
            {
                continue;
            }
            if rust
                && node.kind() == "mod_item"
                && let Some(name) = node.child_by_field_name("name")
            {
                let name = text(name, source)?;
                if name.len() > MAX_NAME_BYTES {
                    return Err(skipped(CodeIndexSkip::NodeBudget));
                }
                scope.push((depth, name));
            }
            if (language == FactsLanguage::CSharp || script)
                && csharp_type(node.kind())
                && let Some(name) = node.child_by_field_name("name")
            {
                owners.push((depth, text(name, source)?));
            }
            let start = pending.len();
            for (child, field) in syntax_children(node) {
                budget.check(depth, pending.len())?;
                let first = line_number(offset + child.start_position().row)?;
                let last = line_number(offset + child.end_position().row)?;
                if touches(changed, first, last)
                    && (!declarations
                        || (child.is_named()
                            && (!identifier(child)
                                || matches!(node.kind(), "const_spec" | "enum_body"))
                            && (child.kind() != "expression_statement"
                                || text(child, source)?
                                    .trim_start()
                                    .strip_prefix("exports")
                                    .is_some_and(|rest| rest.trim_start().starts_with('.')))
                            && !matches!(
                                field,
                                Some("value" | "right" | "parameters" | "return_type")
                            )))
                {
                    pending.push((
                        child,
                        depth + 1,
                        broken,
                        in_block || matches!(node.kind(), "block" | "statement_block"),
                        node.kind(),
                        field,
                    ));
                }
            }
            pending[start..].reverse();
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
        let number = line_number(offset + row)?;
        if !touches(changed, number, number) {
            continue;
        }
        budget.visit(0, 0)?;
        for name in syntax_words("markup", line) {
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
    review: &mut SyntaxBudget,
) -> Result<SyntaxFacts> {
    let started = Instant::now();
    let allocated_bytes = review.allocated_bytes;
    let mut budget = Budget {
        deadline: started
            + MAX_STRUCTURAL_PARSE_DURATION.min(MAX_SYNTAX_DURATION.saturating_sub(review.elapsed)),
        visited: [0; 2],
        declarations: false,
        review,
    };
    let result = parse_facts(path, source, lines, &mut budget);
    budget.review.elapsed += started.elapsed();
    match result {
        Err(Error::CodeIndexSkipped {
            reason: reason @ (CodeIndexSkip::NodeBudget | CodeIndexSkip::ParseTimeout),
        }) => {
            budget.review.allocated_bytes = allocated_bytes;
            Ok(SyntaxFacts { word_scan: Some(reason), ..SyntaxFacts::default() })
        }
        result => result,
    }
}

fn parse_facts(
    path: &str,
    source: &str,
    lines: &[RangeInclusive<u32>],
    budget: &mut Budget,
) -> Result<SyntaxFacts> {
    budget.check(0, 0)?;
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
            budget.check(0, 0)?;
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
                word_names(&source[position..end], row, lines, &mut facts, budget)?;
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
            word_names(&source[position..start], row, lines, &mut facts, budget)?;
            row += source[position..open_end].bytes().filter(|b| *b == b'\n').count();
            let tsx = tsx_attribute(&source[start + SCRIPT_OPEN.len()..open_end]);
            let language = FactsLanguage::Indexed(if tsx {
                StructuralLanguage::Tsx
            } else {
                StructuralLanguage::TypeScript
            });
            walk(&source[open_end..close], language, lines, row, budget, &mut facts)?;
            row += source[open_end..close + SCRIPT_CLOSE.len()]
                .bytes()
                .filter(|b| *b == b'\n')
                .count();
            position = close + SCRIPT_CLOSE.len();
        }
        word_names(&source[position..], row, lines, &mut facts, budget)?;
    } else {
        walk(source, language, lines, 0, budget, &mut facts)?;
    }
    let definitions: BTreeSet<_> =
        facts.definitions.iter().map(|name| (name.line, name.name.as_str())).collect();
    facts.references.retain(|name| !definitions.contains(&(name.line, name.name.as_str())));
    Ok(facts)
}
