use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use syn::punctuated::Punctuated;
use syn::visit::Visit;

const MIN_SOURCE_FILES: usize = 1000;
const TEST_CRATE: &str = "test-support";
const REBASE_TODO_FILE: &str = "git-rebase-todo";
const UNRESOLVED: char = '\u{FFFD}';
const PROCESS_TYPE: &str = "Command";
const PROCESS_BUILDER: [&str; 2] = ["child_environment", "command"];
const ARGUMENT_PARSER: &str = "clap";
const SHELL_SCRIPT_FLAGS: [&str; 4] = ["-c", "-lc", "-ec", "-ic"];
const PROGRAM_FIELDS: [&str; 2] = ["program", "script"];
const PROGRAM_TYPES: [&str; 5] = ["Path", "PathBuf", "OsStr", "OsString", "String"];
const PROGRAM_CONSTRUCTORS: [&str; 2] = ["new", "from"];
const PROGRAM_CONVERSIONS: [&str; 3] = ["to_owned", "to_string", "into"];
const ENV_PROGRAM: &str = "env";
const EXEC_FUNCTIONS: [&str; 11] = [
    "execl",
    "execle",
    "execlp",
    "execv",
    "execve",
    "execveat",
    "execvp",
    "execvpe",
    "fexecve",
    "posix_spawn",
    "posix_spawnp",
];
const WRAPPERS: [&str; 7] = ["!", "command", "do", "env", "exec", "then", "time"];
const PROCESS_STARTS: [(&str, usize); 30] = [
    ("agents/src/host_process.rs", 1),
    ("agents/src/microvm/linux.rs", 1),
    ("agents/src/vendor_program.rs", 1),
    ("cli/src/commands/lease.rs", 1),
    ("cli/src/oauth_session.rs", 1),
    ("cli/src/release_lease.rs", 2),
    ("engine/git/src/checkout_filters.rs", 1),
    ("engine/git/src/programs/mod.rs", 2),
    ("engine/git/src/remotes.rs", 1),
    ("engine/git/src/ssh_identity.rs", 4),
    ("engine/git/src/ssh_session.rs", 5),
    ("engine/git/src/structural_helper.rs", 1),
    ("engine/git/src/tags.rs", 1),
    ("engine/lore-wire/src/client.rs", 1),
    ("gitvane-core/src/app_install.rs", 7),
    ("gitvane-core/src/run_host.rs", 1),
    ("gitvane-gpui/src/qa_bridge/mod.rs", 1),
    ("gitvane-gpui/src/runtime/web_view.rs", 1),
    ("gitvane-terminal/src/pty.rs", 1),
    ("providers/remote/src/ssh_destination.rs", 1),
    ("providers/remote/src/ssh_invocation.rs", 1),
    ("providers/remote/src/ssh_launcher.rs", 1),
    ("providers/remote/src/ssh_staging.rs", 1),
    ("providers/remote/src/ssh_tunnel.rs", 1),
    ("providers/src/credential_helper.rs", 1),
    ("providers/src/git_config_credentials.rs", 1),
    ("providers/src/password_manager.rs", 1),
    ("shared-types/src/child_environment.rs", 1),
    ("webview-wpe/src/isolation.rs", 1),
    ("workspace-runtime/src/workdir_files.rs", 3),
];

type Values = BTreeMap<String, Vec<syn::Expr>>;

fn names_git(program: &str) -> bool {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "git" || name.starts_with("git-") && name != REBASE_TODO_FILE)
}

fn literal_git(value: &syn::Expr) -> Option<String> {
    let syn::Expr::Lit(literal) = value else { return None };
    let syn::Lit::Str(text) = &literal.lit else { return None };
    Some(text.value()).filter(|text| names_git(text))
}

fn script_starts_git(script: &str) -> bool {
    script.split([';', '|', '&', '(', '`', '{', '\n']).any(|command| {
        command
            .split_whitespace()
            .map(|word| word.trim_matches(['"', '\'', ')', '}']))
            .find(|word| {
                !word.is_empty()
                    && !WRAPPERS.contains(word)
                    && !word.split_once('=').is_some_and(|(name, _)| !name.contains('/'))
            })
            .is_some_and(names_git)
    })
}

fn segments(path: &syn::Path) -> Vec<String> {
    path.segments.iter().map(|segment| segment.ident.to_string()).collect()
}

#[derive(Default)]
struct Names {
    values: Values,
    aliases: HashMap<String, Vec<String>>,
}

impl Names {
    fn alias(&mut self, alias: Option<&syn::Ident>, name: &syn::Ident, prefix: &[String]) {
        let mut full = prefix.to_vec();
        if name != "self" {
            full.push(name.to_string());
        }
        let alias = alias.map(ToString::to_string).or_else(|| full.last().cloned());
        if let Some(alias) = alias {
            self.aliases.insert(alias, full);
        }
    }

    fn import(&mut self, tree: &syn::UseTree, prefix: &mut Vec<String>) {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.import(&path.tree, prefix);
                prefix.pop();
            }
            syn::UseTree::Name(name) => self.alias(None, &name.ident, prefix),
            syn::UseTree::Rename(rename) => {
                self.alias(Some(&rename.rename), &rename.ident, prefix);
            }
            syn::UseTree::Group(group) => {
                for tree in &group.items {
                    self.import(tree, prefix);
                }
            }
            syn::UseTree::Glob(_) => {}
        }
    }

    fn full_path(&self, path: &syn::Path) -> Vec<String> {
        let mut names = segments(path);
        for _ in 0..self.aliases.len() {
            let Some(full) = self.aliases.get(&names[0]) else { break };
            if full[..] == names[..full.len().min(names.len())] {
                break;
            }
            names = [full.as_slice(), &names[1..]].concat();
        }
        names
    }
}

impl<'ast> Visit<'ast> for Names {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.import(&item.tree, &mut Vec::new());
    }

    fn visit_item_type(&mut self, item: &'ast syn::ItemType) {
        if let syn::Type::Path(path) = item.ty.as_ref() {
            self.aliases.insert(item.ident.to_string(), segments(&path.path));
        }
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        self.values.entry(item.ident.to_string()).or_default().push((*item.expr).clone());
    }

    fn visit_impl_item_const(&mut self, item: &'ast syn::ImplItemConst) {
        self.values.entry(item.ident.to_string()).or_default().push(item.expr.clone());
    }

    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        self.values.entry(item.ident.to_string()).or_default().push((*item.expr).clone());
    }
}

#[derive(Default)]
struct LocalValues(Values);

impl<'ast> Visit<'ast> for LocalValues {
    fn visit_local(&mut self, local: &'ast syn::Local) {
        let mut pattern = &local.pat;
        while let syn::Pat::Type(typed) = pattern {
            pattern = &typed.pat;
        }
        if let (syn::Pat::Ident(name), Some(init)) = (pattern, &local.init) {
            self.0.entry(name.ident.to_string()).or_default().push((*init.expr).clone());
        }
        syn::visit::visit_local(self, local);
    }
}

struct Source<'a> {
    names: &'a Names,
    workspace: &'a Values,
    locals: Vec<Values>,
    literals: Vec<Vec<String>>,
    env_depths: BTreeSet<usize>,
    starts: usize,
    offenders: Vec<String>,
}

impl Source<'_> {
    fn texts(&self, value: &syn::Expr, seen: &RefCell<BTreeSet<String>>) -> Vec<String> {
        let unresolved = || vec![UNRESOLVED.to_string()];
        let texts = |value: &syn::Expr| self.texts(value, seen);
        let last = |block: &syn::Block| match block.stmts.last() {
            Some(syn::Stmt::Expr(value, None)) => texts(value),
            _ => unresolved(),
        };
        match value {
            syn::Expr::Lit(literal) => match &literal.lit {
                syn::Lit::Str(text) => vec![text.value()],
                syn::Lit::CStr(text) => vec![text.value().to_string_lossy().into_owned()],
                syn::Lit::ByteStr(text) => {
                    vec![String::from_utf8_lossy(&text.value()).into_owned()]
                }
                _ => unresolved(),
            },
            syn::Expr::Reference(reference) => texts(&reference.expr),
            syn::Expr::Paren(inner) => texts(&inner.expr),
            syn::Expr::Group(inner) => texts(&inner.expr),
            syn::Expr::Try(inner) => texts(&inner.expr),
            syn::Expr::Unary(inner) => texts(&inner.expr),
            syn::Expr::Block(block) => last(&block.block),
            syn::Expr::If(choice) => {
                let mut found = last(&choice.then_branch);
                if let Some((_, other)) = &choice.else_branch {
                    found.extend(texts(other));
                }
                found
            }
            syn::Expr::Match(choice) => {
                choice.arms.iter().flat_map(|arm| texts(&arm.body)).collect()
            }
            syn::Expr::Array(array) => array.elems.iter().flat_map(texts).collect(),
            syn::Expr::Index(index) => texts(&index.expr),
            syn::Expr::MethodCall(call) => match call.args.first() {
                Some(argument) if call.method == "join" => texts(argument),
                Some(argument) if call.method == "with_file_name" => texts(argument),
                _ => texts(&call.receiver),
            },
            syn::Expr::Call(call) => match call.args.first() {
                Some(argument) => texts(argument),
                None => unresolved(),
            },
            syn::Expr::Macro(call) => self.macro_texts(&call.mac, seen),
            syn::Expr::Path(path) => {
                let names = self.names.full_path(&path.path);
                let name = names.last().expect("a path has a segment");
                if !seen.borrow_mut().insert(name.clone()) {
                    return unresolved();
                }
                let values = self
                    .locals
                    .iter()
                    .rev()
                    .find_map(|scope| scope.get(name))
                    .or_else(|| self.names.values.get(name))
                    .or_else(|| self.workspace.get(name));
                match values {
                    Some(values) => values.iter().flat_map(texts).collect(),
                    None => unresolved(),
                }
            }
            _ => unresolved(),
        }
    }

    fn macro_texts(&self, call: &syn::Macro, seen: &RefCell<BTreeSet<String>>) -> Vec<String> {
        let parser = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        let Ok(arguments) = call.parse_body_with(parser) else {
            return vec![UNRESOLVED.to_string()];
        };
        if call.path.is_ident("concat") {
            let parts = arguments.iter().map(|value| self.texts(value, seen).concat());
            return vec![parts.collect()];
        }
        let mut arguments = arguments.iter();
        let Some(template) = arguments.next() else { return Vec::new() };
        if !call.path.is_ident("format") {
            return std::iter::once(template)
                .chain(arguments)
                .flat_map(|value| self.texts(value, seen))
                .collect();
        }
        let mut text = String::new();
        let template = self.texts(template, seen).concat();
        let mut rest = template.as_str();
        while let Some((before, after)) = rest.split_once('{') {
            let Some((name, after)) = after.split_once('}') else { break };
            text.push_str(before);
            rest = after;
            let value = match syn::parse_str::<syn::Expr>(name) {
                Ok(name) => Some(self.texts(&name, seen)),
                Err(_) => arguments.next().map(|value| self.texts(value, seen)),
            };
            match value.as_deref() {
                Some([value]) => text.push_str(value),
                _ => text.push(UNRESOLVED),
            }
        }
        text.push_str(rest);
        vec![text]
    }

    fn start(&mut self, program: Option<&syn::Expr>) {
        self.starts += 1;
        if let Some(program) = program {
            self.offend_program(program);
        }
    }

    fn offend_program(&mut self, program: &syn::Expr) {
        let texts = self.texts(program, &RefCell::default());
        let runs_env =
            |text: &String| Path::new(text).file_name().is_some_and(|name| name == ENV_PROGRAM);
        if texts.iter().any(runs_env) {
            self.env_depths.insert(self.literals.len());
        }
        self.offenders
            .extend(texts.into_iter().filter(|text| names_git(text) || script_starts_git(text)));
    }

    fn starts_process(&self, function: &syn::Expr) -> bool {
        let syn::Expr::Path(path) = function else { return false };
        let names = self.names.full_path(&path.path);
        names.ends_with(&PROCESS_BUILDER.map(str::to_owned))
            || matches!(names.as_slice(), [.., owner, name] if owner == PROCESS_TYPE && name == "new")
                && !names.iter().any(|name| name == ARGUMENT_PARSER)
    }

    fn function(&mut self, block: &syn::Block, visit: impl FnOnce(&mut Self)) {
        let mut locals = LocalValues::default();
        locals.visit_block(block);
        self.locals.push(locals.0);
        self.literals.push(Vec::new());
        visit(self);
        let runs_env = self.env_depths.remove(&self.literals.len());
        self.locals.pop();
        let literals = self.literals.pop().expect("the function's own literals");
        let runs_script = literals.iter().any(|text| SHELL_SCRIPT_FLAGS.contains(&text.as_str()));
        self.offenders.extend(literals.into_iter().filter(|text| {
            runs_env && names_git(text) || (runs_env || runs_script) && script_starts_git(text)
        }));
    }

    fn remember(&mut self, value: &syn::Expr) {
        let texts = self.texts(value, &RefCell::default());
        if let Some(literals) = self.literals.last_mut() {
            literals.extend(texts);
        }
    }
}

impl<'ast> Visit<'ast> for Source<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.function(&item.block, |source| syn::visit::visit_item_fn(source, item));
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.function(&item.block, |source| syn::visit::visit_impl_item_fn(source, item));
    }

    fn visit_expr_lit(&mut self, literal: &'ast syn::ExprLit) {
        self.remember(&syn::Expr::Lit(literal.clone()));
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        let value = syn::Expr::Path(path.clone());
        if self.starts_process(&value) {
            self.start(None);
        } else if segments(&path.path).last().is_some_and(|name| name.to_uppercase() == *name) {
            self.remember(&value);
        }
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if self.starts_process(&call.func) {
            self.start(call.args.first());
            for argument in &call.args {
                self.visit_expr(argument);
            }
            return;
        }
        if let syn::Expr::Path(path) = call.func.as_ref()
            && let Some(name) = self.names.full_path(&path.path).last()
            && EXEC_FUNCTIONS.contains(&name.as_str())
        {
            self.start(call.args.first());
        }
        if let syn::Expr::Path(path) = call.func.as_ref()
            && let [.., owner, name] = self.names.full_path(&path.path).as_slice()
            && PROGRAM_TYPES.contains(&owner.as_str())
            && PROGRAM_CONSTRUCTORS.contains(&name.as_str())
        {
            self.offenders.extend(call.args.first().and_then(literal_git));
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "exec" && call.args.is_empty() {
            self.start(None);
        }
        if PROGRAM_CONVERSIONS.iter().any(|conversion| call.method == conversion) {
            self.offenders.extend(literal_git(&call.receiver));
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_field_value(&mut self, field: &'ast syn::FieldValue) {
        if let syn::Member::Named(name) = &field.member
            && PROGRAM_FIELDS.iter().any(|program| name == program)
        {
            self.offend_program(&field.expr);
        }
        syn::visit::visit_field_value(self, field);
    }

    fn visit_macro(&mut self, call: &'ast syn::Macro) {
        let list = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(values) = call.parse_body_with(list) {
            for value in &values {
                Visit::visit_expr(self, value);
            }
        } else if let Ok(statements) = call.parse_body_with(syn::Block::parse_within) {
            for statement in &statements {
                Visit::visit_stmt(self, statement);
            }
        } else {
            let text: String = call.tokens.to_string().split_whitespace().collect();
            self.starts += text.matches("Command::new(").count();
            self.starts += text.matches("child_environment::command(").count();
            self.starts += text.matches(".exec()").count();
        }
    }
}

struct Scan {
    starts: BTreeMap<String, usize>,
    offenders: Vec<(String, String)>,
}

fn scan(sources: &[(String, String)]) -> Scan {
    let mut workspace = Values::new();
    let mut parsed = Vec::new();
    for (path, text) in sources {
        let file = syn::parse_file(text).unwrap_or_else(|error| panic!("{path}: {error}"));
        let mut names = Names::default();
        names.visit_file(&file);
        for (name, values) in &names.values {
            workspace.entry(name.clone()).or_default().extend(values.iter().cloned());
        }
        parsed.push((path, file, names));
    }
    let mut scan = Scan { starts: BTreeMap::new(), offenders: Vec::new() };
    for (path, file, names) in &parsed {
        let mut source = Source {
            names,
            workspace: &workspace,
            locals: Vec::new(),
            literals: Vec::new(),
            env_depths: BTreeSet::new(),
            starts: 0,
            offenders: Vec::new(),
        };
        source.visit_file(file);
        if source.starts > 0 {
            scan.starts.insert((*path).clone(), source.starts);
        }
        scan.offenders.extend(source.offenders.into_iter().map(|text| ((*path).clone(), text)));
    }
    scan
}

fn rust_files(directory: &Path, files: &mut BTreeSet<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("read directory") {
        let path = entry.expect("read entry").path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.insert(path);
        }
    }
}

fn source_directories(directory: &Path, found: &mut BTreeSet<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("read directory") {
        let path = entry.expect("read entry").path();
        let name = path.file_name().expect("entry name").to_str().expect("UTF-8 name");
        if !path.is_dir() || [TEST_CRATE, "tests", "target", "vendor"].contains(&name) {
            continue;
        }
        if name == "src" {
            found.insert(path);
        } else {
            source_directories(&path, found);
        }
    }
}

fn workspace_members(root: &Path) -> BTreeSet<PathBuf> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).expect("workspace manifest");
    let (_, members) = manifest.split_once("members = [").expect("workspace members");
    let (members, _) = members.split_once(']').expect("end of the workspace members");
    members
        .split(',')
        .map(|member| member.trim().trim_matches('"'))
        .filter(|member| !member.is_empty() && !member.ends_with(TEST_CRATE))
        .map(|member| root.join(member).join("src"))
        .collect()
}

#[test]
fn every_way_to_start_git_is_found() {
    let tools = "pub const TOOL: &str = \"/usr/bin/git\"; pub static LFS: &str = \"git-lfs\"; \
                 pub const FLAG: &str = \"-c\"; pub const SAFE: &str = \"ssh\";";
    let planted = [
        "fn run() { Command::new(\"git\"); }",
        "fn run() { std::process::Command::new(\"/usr/bin/git\"); }",
        "use tokio::process::Command as Started; fn run() { Started::new(\"git\"); }",
        "use std::process as p; fn run() { p::Command::new(\"git\"); }",
        "fn run() { shared_types::child_environment::command(\"git\"); }",
        "use shared_types::child_environment as c; fn run() { c::command(crate::tools::TOOL); }",
        "use shared_types::child_environment::command; fn run() { command(\"git\"); }",
        "type Started = std::process::Command; fn run() { Started::new(\"git\"); }",
        "use crate::tools::TOOL; fn run() { Command::new(TOOL); }",
        "use crate::tools::TOOL as T; fn run() { Command::new(&T); }",
        "fn run() { Command::new(crate::tools::LFS); }",
        "fn run() { let tool = \"git\"; Command::new(tool); }",
        "fn run(d: &str) { let tool = format!(\"{d}/git\"); Command::new(&tool); }",
        "fn run(d: &str) { Command::new(format!(\"{}/{}\", d, \"git\")); }",
        "fn run(d: &Path) { Command::new(d.join(\"git-upload-pack\")); }",
        "fn run(a: bool) { Command::new(if a { \"ssh\" } else { \"git\" }); }",
        "fn run() { assert!(Command::new(\"git\").status().is_ok()); }",
        "fn run() { select! { Command::new(\"git\"); wait(); } }",
        "fn run() { Command::new(\"sh\").arg(\"-c\").arg(\"cd x && git status\"); }",
        "fn run() { Command::new(\"sh\").args([crate::tools::FLAG, \"exec git gc\"]); }",
        "fn run() { libc::execvp(c\"git\", arguments); }",
        "fn run() { rustix::runtime::execve(\"git\", arguments, environment); }",
        "fn run() { libc::posix_spawn(\"git\"); }",
        "fn run() { start(Invocation::Direct { program: OsStr::new(\"git\") }); }",
        "fn run() { start(Path::new(\"git\")); }",
        "fn run() { start(std::path::PathBuf::from(\"/usr/bin/git-lfs\")); }",
        "fn run() { start(String::from(\"git\")); }",
        "fn run() { start(String::from(\"git-lfs\")); }",
        "fn run() { start(\"git\".to_owned()); }",
        "fn run() { start(\"git-lfs\".to_string()); }",
        "fn run() { Command::new(\"env\").arg(\"git\"); }",
        "fn run() { Command::new(\"/usr/bin/env\").args([\"-i\", \"git-lfs\"]); }",
    ];
    let mut missed = Vec::new();
    for source in planted {
        let found = scan(&[
            ("tools.rs".to_owned(), tools.to_owned()),
            ("planted.rs".to_owned(), source.to_owned()),
        ]);
        if found.offenders.is_empty() {
            missed.push(source);
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");

    let allowed = [
        ("use crate::tools::SAFE; fn run() { Command::new(SAFE).arg(\"git\"); }", 1),
        ("fn run() { clap::Command::new(\"git\"); }", 0),
        ("use clap::Command; fn run() { Command::new(\"git\"); }", 0),
        ("fn run(program: &str) { Command::new(program).exec(); }", 2),
        ("fn run() { start(Command::new); }", 1),
    ];
    let mut wrong = Vec::new();
    for (source, starts) in allowed {
        let found = scan(&[
            ("tools.rs".to_owned(), tools.to_owned()),
            ("allowed.rs".to_owned(), source.to_owned()),
        ]);
        let counted: usize = found.starts.values().sum();
        if !found.offenders.is_empty() || counted != starts {
            wrong.push((source, found.offenders, counted));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn no_product_code_starts_the_git_program() {
    let crates =
        Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("crates directory");
    let members = workspace_members(crates.parent().expect("workspace directory"));
    let mut directories = BTreeSet::new();
    source_directories(crates, &mut directories);
    assert!(members.is_subset(&directories), "every member's sources are read");
    let mut files = BTreeSet::new();
    for directory in &directories {
        let before = files.len();
        rust_files(directory, &mut files);
        assert!(files.len() > before, "{} has no Rust source", directory.display());
    }
    assert!(files.len() >= MIN_SOURCE_FILES, "{}", files.len());

    let sources: Vec<(String, String)> = files
        .iter()
        .map(|path| {
            let name = path.strip_prefix(crates).expect("path below crates");
            let text = std::fs::read_to_string(path).expect("read Rust source");
            (name.to_str().expect("UTF-8 path").to_owned(), text)
        })
        .collect();
    let found = scan(&sources);
    let listed: BTreeMap<String, usize> =
        PROCESS_STARTS.iter().map(|(path, count)| ((*path).to_owned(), *count)).collect();
    assert_eq!(found.starts, listed, "process starts differ from the list");
    assert!(found.offenders.is_empty(), "{:#?}", found.offenders);
}
