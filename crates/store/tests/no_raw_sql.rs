use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::visit::{self, Visit};
use syn::{Expr, ExprCall, ImplItemFn, ItemFn, ItemUse, Lit, Macro, TypePath, UseTree};

const ALLOWED_RAW_SQL_CALLS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "crates/store/src/job_sequence_ledger.rs",
        "with_capacity",
        "sql_query",
        "MAX_PAGE_COUNT_PRAGMA",
        "SQLite page limit verification",
    ),
    (
        "crates/store/src/job_sequence_ledger.rs",
        "with_capacity",
        "sql_query",
        "ATTACH_HISTORY",
        "SQLite attached ledger database",
    ),
    (
        "crates/store/src/job_sequence_ledger.rs",
        "with_capacity",
        "sql_query",
        "HISTORY_MAX_PAGE_COUNT_PRAGMA",
        "SQLite attached page limit verification",
    ),
    (
        "crates/store/src/job_sequence_ledger.rs",
        "put",
        "sql",
        "rowid",
        "SQLite implicit insertion order",
    ),
    (
        "crates/store/src/job_sequence_ledger.rs",
        "history_page_limit",
        "sql_query",
        "HISTORY_MAX_PAGE_COUNT_PRAGMA",
        "SQLite attached page limit read",
    ),
    (
        "crates/store/src/job_sequence_ledger.rs",
        "history_page_count",
        "sql_query",
        "HISTORY_PAGE_COUNT_PRAGMA",
        "SQLite attached page count read",
    ),
    (
        "crates/store/src/job_sequence_ledger.rs",
        "set_history_page_limit",
        "sql_query",
        "HISTORY_MAX_PAGE_COUNT_PRAGMA",
        "SQLite attached page limit update verification",
    ),
    (
        "crates/store/src/advisory/queries.rs",
        "validate_migration_history",
        "sql_query",
        "TABLES_SQL",
        "sqlite_master table inventory",
    ),
    (
        "crates/store/src/advisory/queries.rs",
        "validate_migration_history",
        "sql_query",
        "MIGRATION_TABLE_SQL",
        "sqlite_master migration history",
    ),
    (
        "crates/store/src/advisory/queries.rs",
        "occupied_bytes",
        "sql_query",
        "BYTES_SQL",
        "SQLite page count and page size functions",
    ),
    (
        "crates/store/src/sql/repositories/review_analysis.rs",
        "backfill_review_analysis_sections",
        "sql_query",
        "PRAGMA user_version",
        "SQLite user version introspection",
    ),
];

#[derive(Default)]
struct RawSqlCalls {
    function: String,
    calls: Vec<(String, String, String)>,
    module_aliases: HashMap<String, Vec<String>>,
}

fn is_diesel_module(name: &str) -> bool {
    matches!(name, "diesel" | "dsl" | "expression" | "query_builder" | "functions")
}

fn module_aliases(
    tree: &UseTree,
    path: &mut Vec<String>,
    aliases: &mut HashMap<String, Vec<String>>,
) {
    match tree {
        UseTree::Path(segment) => {
            path.push(segment.ident.to_string());
            module_aliases(&segment.tree, path, aliases);
            path.pop();
        }
        UseTree::Group(group) => {
            for item in &group.items {
                module_aliases(item, path, aliases);
            }
        }
        UseTree::Rename(rename)
            if is_diesel_module(&rename.ident.to_string())
                && (path.first().is_some_and(|root| root == "diesel")
                    || path.is_empty() && rename.ident == "diesel") =>
        {
            let mut target = path.clone();
            target.push(rename.ident.to_string());
            aliases.insert(rename.rename.to_string(), target);
        }
        UseTree::Name(name)
            if is_diesel_module(&name.ident.to_string())
                && (path.first().is_some_and(|root| root == "diesel")
                    || path.is_empty() && name.ident == "diesel") =>
        {
            let mut target = path.clone();
            target.push(name.ident.to_string());
            aliases.insert(name.ident.to_string(), target);
        }
        _ => {}
    }
}

fn diesel_segments(segments: Vec<String>, aliases: &HashMap<String, Vec<String>>) -> Vec<String> {
    let Some(root) = segments.first() else {
        return segments;
    };
    if let Some(target) = aliases.get(root) {
        target.iter().cloned().chain(segments.into_iter().skip(1)).collect()
    } else {
        segments
    }
}

fn raw_argument(argument: &Expr) -> String {
    match argument {
        Expr::Path(path) => path.path.segments.last().expect("raw SQL path").ident.to_string(),
        Expr::Lit(argument) => match &argument.lit {
            Lit::Str(value) => value.value(),
            _ => panic!("raw SQL argument is not a string"),
        },
        _ => panic!("raw SQL argument identity is not static"),
    }
}

fn macro_argument(tokens: &[TokenTree], index: usize) -> String {
    let argument = tokens[index + 1..].iter().find_map(|token| match token {
        TokenTree::Group(group) if group.delimiter() == Delimiter::Parenthesis => Some(group),
        TokenTree::Punct(punctuation) if punctuation.as_char() == ';' => None,
        _ => None,
    });
    let Some(argument) = argument else {
        return "macro token".to_owned();
    };
    let Some(TokenTree::Literal(literal)) = argument.stream().into_iter().next() else {
        return "macro token".to_owned();
    };
    match syn::parse_str::<syn::LitStr>(&literal.to_string()) {
        Ok(value) => value.value(),
        Err(_) => "macro token".to_owned(),
    }
}

fn macro_raw_calls(
    tokens: TokenStream,
    function: &str,
    calls: &mut Vec<(String, String, String)>,
    aliases: &HashMap<String, Vec<String>>,
) {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let mut aliases = aliases.clone();
    for (index, token) in tokens.iter().enumerate() {
        if let TokenTree::Group(group) = token {
            macro_raw_calls(group.stream(), function, calls, &aliases);
        }
        let Some(TokenTree::Ident(ident)) = tokens.get(index) else {
            continue;
        };
        if ident == "use"
            && let Some(end) = tokens[index..].iter().position(|token| token.to_string() == ";")
        {
            let import: TokenStream = tokens[index..=index + end].iter().cloned().collect();
            if let Ok(item) = syn::parse2::<ItemUse>(import) {
                raw_imports(&item.tree, &mut Vec::new(), function, calls);
                module_aliases(&item.tree, &mut Vec::new(), &mut aliases);
            }
        }
        let next_is_call = matches!(
            tokens.get(index + 1),
            Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Parenthesis
        );
        let next_is_generic = tokens.get(index + 1).is_some_and(|token| token.to_string() == ":")
            && tokens.get(index + 2).is_some_and(|token| token.to_string() == ":")
            && tokens.get(index + 3).is_some_and(|token| token.to_string() == "<");
        let preceded_by_dsl = index >= 3
            && tokens[index - 3].to_string() == "dsl"
            && tokens[index - 2].to_string() == ":"
            && tokens[index - 1].to_string() == ":";
        let path = if index >= 3
            && tokens[index - 1].to_string() == ":"
            && tokens[index - 2].to_string() == ":"
        {
            let mut start = index - 3;
            while start >= 3
                && tokens[start - 1].to_string() == ":"
                && tokens[start - 2].to_string() == ":"
            {
                start -= 3;
            }
            let mut segments = Vec::new();
            for token in tokens[start..=index].iter() {
                if let TokenTree::Ident(ident) = token {
                    segments.push(ident.to_string());
                }
            }
            diesel_segments(segments, &aliases)
        } else {
            Vec::new()
        };
        let diesel_path = path.first().is_some_and(|root| root == "diesel");
        let preceded_by_dsl = preceded_by_dsl
            || path.get(path.len().saturating_sub(2)).is_some_and(|parent| parent == "dsl");
        let kind = if ident == "sql_query" && diesel_path && (next_is_call || next_is_generic) {
            Some("sql_query")
        } else if ident == "SqlLiteral"
            && diesel_path
            && tokens.get(index + 1).is_some_and(|token| token.to_string() == "<")
        {
            Some("SqlLiteral")
        } else if ident == "sql"
            && diesel_path
            && (next_is_call || next_is_generic)
            && preceded_by_dsl
        {
            Some("sql fragment")
        } else {
            None
        };
        if let Some(kind) = kind {
            calls.push((function.to_owned(), kind.to_owned(), macro_argument(&tokens, index)));
        }
    }
}

fn raw_imports(
    tree: &UseTree,
    path: &mut Vec<String>,
    function: &str,
    calls: &mut Vec<(String, String, String)>,
) {
    match tree {
        UseTree::Path(segment) => {
            path.push(segment.ident.to_string());
            raw_imports(&segment.tree, path, function, calls);
            path.pop();
        }
        UseTree::Group(group) => {
            for item in &group.items {
                raw_imports(item, path, function, calls);
            }
        }
        UseTree::Name(name) => record_raw_import(path, &name.ident, function, calls),
        UseTree::Rename(rename) => record_raw_import(path, &rename.ident, function, calls),
        UseTree::Glob(_) => {
            for (module, name, kind) in [
                (&["diesel"][..], "sql_query", "sql_query"),
                (&["diesel", "dsl"][..], "sql", "sql fragment"),
                (&["diesel", "dsl"][..], "sql_query", "sql_query"),
                (&["diesel", "expression"][..], "SqlLiteral", "SqlLiteral"),
                (&["diesel", "expression", "dsl"][..], "sql", "sql fragment"),
                (&["diesel", "query_builder", "functions"][..], "sql_query", "sql_query"),
            ] {
                if path.iter().map(String::as_str).eq(module.iter().copied()) {
                    calls.push((
                        function.to_owned(),
                        kind.to_owned(),
                        format!("glob import: {name}"),
                    ));
                }
            }
        }
    }
}

fn record_raw_import(
    path: &[String],
    ident: &syn::Ident,
    function: &str,
    calls: &mut Vec<(String, String, String)>,
) {
    let segments: Vec<&str> = path.iter().map(String::as_str).collect();
    let kind = match (segments.as_slice(), ident.to_string().as_str()) {
        (["diesel", "dsl"], "sql") => "sql fragment",
        (["diesel", "expression", "dsl"], "sql") => "sql fragment",
        (["diesel"], "sql_query") | (["diesel", "dsl"], "sql_query") => "sql_query",
        (["diesel", "query_builder", "functions"], "sql_query") => "sql_query",
        (["diesel", "expression"], "SqlLiteral") => "SqlLiteral",
        _ => return,
    };
    calls.push((function.to_owned(), kind.to_owned(), "import".to_owned()));
}

impl<'ast> Visit<'ast> for RawSqlCalls {
    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        raw_imports(&item.tree, &mut Vec::new(), &self.function, &mut self.calls);
        module_aliases(&item.tree, &mut Vec::new(), &mut self.module_aliases);
        visit::visit_item_use(self, item);
    }

    fn visit_macro(&mut self, item: &'ast Macro) {
        macro_raw_calls(item.tokens.clone(), &self.function, &mut self.calls, &self.module_aliases);
        visit::visit_macro(self, item);
    }

    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        let previous = std::mem::replace(&mut self.function, item.sig.ident.to_string());
        visit::visit_item_fn(self, item);
        self.function = previous;
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        let previous = std::mem::replace(&mut self.function, item.sig.ident.to_string());
        visit::visit_impl_item_fn(self, item);
        self.function = previous;
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(path) = call.func.as_ref() {
            let segments = diesel_segments(
                path.path.segments.iter().map(|segment| segment.ident.to_string()).collect(),
                &self.module_aliases,
            );
            let is_diesel = segments.first().is_some_and(|root| root == "diesel");
            let kind = segments.last().map(String::as_str);
            let parent = segments.iter().rev().nth(1).map(String::as_str);
            if is_diesel
                && (kind == Some("sql_query") || kind == Some("sql") && parent == Some("dsl"))
            {
                self.calls.push((
                    self.function.clone(),
                    kind.expect("raw SQL call kind").to_owned(),
                    raw_argument(call.args.first().expect("raw SQL argument")),
                ));
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_type_path(&mut self, path: &'ast TypePath) {
        if diesel_segments(
            path.path.segments.iter().map(|segment| segment.ident.to_string()).collect(),
            &self.module_aliases,
        )
        .first()
        .is_some_and(|root| root == "diesel")
            && path.path.segments.last().is_some_and(|segment| segment.ident == "SqlLiteral")
        {
            self.calls.push((self.function.clone(), "SqlLiteral".to_owned(), "type".to_owned()));
        }
        visit::visit_type_path(self, path);
    }
}

#[test]
fn macro_bodies_and_invocations_expose_raw_sql() {
    let source = syn::parse_file(
        "macro_rules! hidden { () => { diesel::sql_query(\"SELECT 1\"); use crate::sql::schema; } }\
         fn call() { hidden!(); wrapper!(diesel::dsl::sql::<diesel::sql_types::Text>(\"x\"), diesel::dsl::sql(\"x\"), diesel::expression::SqlLiteral<Text>, crate::sql::schema); }\
         fn direct() { diesel::sql_query(\"SELECT 1\"); diesel::dsl::sql::<Text>(\"x\"); sql::<Text>(\"x\"); let _ = crate::sql::schema::table; }",
    )
    .expect("macro fixture parses");
    let mut visitor = RawSqlCalls::default();
    visitor.visit_file(&source);
    assert_eq!(visitor.calls.len(), 6);
    assert!(visitor.calls.iter().any(|(_, kind, _)| kind == "sql_query"));
    assert!(visitor.calls.iter().any(|(_, kind, _)| kind == "sql fragment"));
    assert!(visitor.calls.iter().any(|(_, kind, _)| kind == "SqlLiteral"));
}

#[test]
fn aliased_raw_imports_are_detected() {
    let source = syn::parse_file(
        "use diesel::{sql_query as raw, dsl::sql as fragment, expression::SqlLiteral as Literal};\
         use ::diesel::dsl::sql as rooted;\
         pub use diesel::sql_query as exported;\
         macro_rules! hidden { () => { use diesel::dsl::sql as raw_sql; } }\
         fn call() { raw(\"SELECT 1\"); fragment::<Text>(\"x\"); wrapper!(use diesel::sql_query as query;); }",
    )
    .expect("alias fixture parses");
    let mut visitor = RawSqlCalls::default();
    visitor.visit_file(&source);
    assert_eq!(visitor.calls.len(), 7);
    assert!(visitor.calls.iter().all(|(_, _, argument)| argument == "import"));
}

#[test]
fn diesel_glob_imports_expose_raw_entry_points() {
    let source = syn::parse_file(
        "use diesel::dsl::*; use diesel::*; use diesel::expression::*; \
         use ::diesel::query_builder::functions::*; \
         use diesel::sql_types::*; fn call() { sql::<Text>(\"x\"); sql_query(\"SELECT 1\"); }",
    )
    .expect("glob fixture parses");
    let mut visitor = RawSqlCalls::default();
    visitor.visit_file(&source);
    assert_eq!(visitor.calls.len(), 5);
    assert!(
        visitor.calls.iter().any(|(_, kind, argument)| {
            kind == "sql fragment" && argument == "glob import: sql"
        })
    );
    assert!(visitor.calls.iter().any(|(_, kind, argument)| {
        kind == "sql_query" && argument == "glob import: sql_query"
    }));
    assert!(visitor.calls.iter().any(|(_, kind, argument)| {
        kind == "SqlLiteral" && argument == "glob import: SqlLiteral"
    }));
}

#[test]
fn non_diesel_sql_imports_are_ignored() {
    let source = syn::parse_file(
        "use crate::sql; use crate::sql::schema; use crate::sql::SqlLiteral; \
         use local::sql_query as query; use diesel::sql_types::{Text, SqlLiteral}; \
         fn call() { let _ = sql::schema::table; }",
    )
    .expect("local import fixture parses");
    assert!(!source.items.is_empty());
    let mut visitor = RawSqlCalls::default();
    visitor.visit_file(&source);
    assert!(visitor.calls.is_empty());
}

#[test]
fn unrelated_qualified_raw_names_are_ignored() {
    let source = syn::parse_file(
        "fn call() { other::sql_query(\"SELECT 1\"); let _: my::SqlLiteral<Text>; wrapper!(other::sql_query(\"SELECT 1\"), my::SqlLiteral<Text>); }",
    )
    .expect("local qualified fixture parses");
    assert!(!source.items.is_empty());
    let mut visitor = RawSqlCalls::default();
    visitor.visit_file(&source);
    assert!(visitor.calls.is_empty());
}

#[test]
fn diesel_module_aliases_expose_raw_entry_points() {
    let source = syn::parse_file(
        "use diesel as db; use diesel::dsl as query; use diesel::expression as expression; \
         fn call() { db::sql_query(\"SELECT 1\"); query::sql::<Text>(\"x\"); let _: expression::SqlLiteral<Text>; \
         wrapper!(db::sql_query(\"SELECT 1\"), query::sql::<Text>(\"x\"), expression::SqlLiteral<Text>); }",
    )
    .expect("module alias fixture parses");
    let mut visitor = RawSqlCalls::default();
    visitor.visit_file(&source);
    assert_eq!(visitor.calls.len(), 6);
}

#[test]
fn imported_diesel_modules_expose_raw_entry_points() {
    let source = syn::parse_file(
        "use diesel::dsl; use diesel::expression; \
         fn call() { dsl::sql::<Text>(\"x\"); let _: expression::SqlLiteral<Text>; }",
    )
    .expect("module import fixture parses");
    let mut visitor = RawSqlCalls::default();
    visitor.visit_file(&source);
    assert_eq!(visitor.calls.len(), 2);
}

#[test]
fn unrelated_sql_methods_are_ignored() {
    let source = syn::parse_file(
        "fn call() { client.sql(\"SELECT 1\"); wrapper!(client.sql(\"SELECT 1\")); }",
    )
    .expect("method fixture parses");
    assert!(!source.items.is_empty());
    let mut visitor = RawSqlCalls::default();
    visitor.visit_file(&source);
    assert!(visitor.calls.is_empty());
}

fn independent_rust_source_count(directory: &Path) -> usize {
    let mut pending = vec![directory.to_path_buf()];
    let mut count = 0;
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).expect("source directory") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                count += 1;
            }
        }
    }
    count
}

fn rust_sources(directory: &Path, sources: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("production source directory") {
        let path = entry.expect("production source entry").path();
        if path.is_dir() {
            rust_sources(&path, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            sources.push(path);
        }
    }
}

#[test]
fn production_sources_have_only_reviewed_raw_sql() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let crates = root.join("crates");
    let crate_directories: Vec<_> = fs::read_dir(&crates)
        .expect("workspace crates")
        .map(|entry| entry.expect("workspace crate entry").path())
        .filter(|path| path.join("src").is_dir())
        .collect();
    assert!(!crate_directories.is_empty());
    let mut sources = Vec::new();
    for crate_directory in &crate_directories {
        rust_sources(&crate_directory.join("src"), &mut sources);
    }
    rust_sources(&root.join("src-tauri/src"), &mut sources);
    let mut observed = Vec::new();
    let mut parsed_store_files = 0usize;
    for source in &sources {
        let relative = source.strip_prefix(&root).expect("workspace source path");
        let content = fs::read_to_string(source).expect("production source text");
        let parsed = syn::parse_file(&content).expect("production Rust parses");
        if relative.starts_with("crates/store/src") {
            parsed_store_files += 1;
        }
        let mut visitor = RawSqlCalls::default();
        visitor.visit_file(&parsed);
        for (function, kind, argument) in visitor.calls {
            observed.push((relative.to_string_lossy().into_owned(), function, kind, argument));
        }
    }
    let expected_store_files = independent_rust_source_count(&root.join("crates/store/src"));
    assert!(expected_store_files > 0);
    assert_eq!(parsed_store_files, expected_store_files);
    let mut offenders = observed.clone();
    for (path, function, kind, argument, reason) in ALLOWED_RAW_SQL_CALLS {
        assert!(!reason.is_empty());
        let found = observed
            .iter()
            .filter(|(observed_path, observed_function, observed_kind, observed_argument)| {
                observed_path.as_str() == *path
                    && observed_function.as_str() == *function
                    && observed_kind.as_str() == *kind
                    && observed_argument.as_str() == *argument
            })
            .count();
        assert_eq!(found, 1, "stale raw SQL allowance: {path}:{function}:{kind}:{argument}");
        offenders.retain(|(observed_path, observed_function, observed_kind, observed_argument)| {
            observed_path.as_str() != *path
                || observed_function.as_str() != *function
                || observed_kind.as_str() != *kind
                || observed_argument.as_str() != *argument
        });
    }
    assert!(offenders.is_empty(), "unreviewed raw SQL calls: {offenders:?}");
}
