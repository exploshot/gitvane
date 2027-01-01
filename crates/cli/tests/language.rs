use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use clap::CommandFactory;
use gitvane_cli::Cli;
use gitvane_cli::help::{
    about_key, after_help_key, argument_key, command_path, german_texts, long_about_key,
    shared_argument_key, translated,
};
use gitvane_cli::language::language_of;
use texts::Language;

use crate::common;

const COMPLETE_GROUPS: &[&str] = &[
    "account",
    "agent",
    "ai",
    "archive",
    "bisect",
    "blame",
    "branch",
    "branch-review",
    "bundle",
    "cat-file",
    "changelog",
    "checkout",
    "checks",
    "cherry-pick",
    "ci",
    "clone",
    "code",
    "code-note",
    "commit",
    "companion",
    "config",
    "conflicts",
    "dependency",
    "describe",
    "device",
    "diff",
    "discard",
    "explain",
    "feedback",
    "fetch",
    "flow",
    "forge",
    "git",
    "graph",
    "grep",
    "history",
    "init",
    "insights",
    "integrate",
    "issue",
    "job",
    "layer",
    "lease",
    "lfs",
    "log",
    "lore",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "mcp",
    "merge",
    "merge-base",
    "multiplan",
    "pr",
    "preview",
    "pull",
    "push",
    "rebase",
    "redo",
    "ref",
    "remote",
    "remote-host",
    "repo",
    "reset",
    "restore",
    "rev-parse",
    "revert",
    "review",
    "schema",
    "settings",
    "show",
    "space",
    "split",
    "stack",
    "stage",
    "stash",
    "status",
    "store",
    "submodule",
    "subtree",
    "switch",
    "tag",
    "team-document",
    "undo",
    "unstage",
    "version",
    "worktree",
];
const GERMAN_LOCALE: &str = "de_DE.UTF-8";
const ENGLISH_LOCALE: &str = "C";

#[derive(Default)]
struct Keys {
    known: BTreeSet<String>,
    required: BTreeSet<String>,
    required_arguments: BTreeSet<(String, String)>,
}

fn collect(command: &clap::Command, path: &str, complete: bool, keys: &mut Keys) {
    keys.known.insert(about_key(path));
    keys.known.insert(long_about_key(path));
    keys.known.insert(after_help_key(path));
    if complete || path.is_empty() || path == command_path("", command) {
        keys.required.insert(about_key(path));
    }
    for argument in command.get_arguments() {
        let key = argument_key(path, argument);
        let shared = shared_argument_key(argument);
        if (complete || argument.is_global_set()) && !argument.is_hide_set() {
            keys.required_arguments.insert((key.clone(), shared.clone()));
        }
        keys.known.extend([key, shared]);
    }
    for subcommand in command.get_subcommands() {
        let complete =
            complete || (path.is_empty() && COMPLETE_GROUPS.contains(&subcommand.get_name()));
        collect(subcommand, &command_path(path, subcommand), complete, keys);
    }
}

#[test]
fn german_help_names_only_real_commands_and_covers_the_finished_groups() {
    let german: BTreeSet<String> = german_texts().unwrap().into_keys().collect();
    let mut keys = Keys::default();
    collect(&Cli::command(), "", false, &mut keys);
    assert!(keys.required.len() > COMPLETE_GROUPS.len());
    let missing: Vec<_> = keys.required.difference(&german).collect();
    assert!(missing.is_empty(), "no German help for {missing:?}");
    assert!(keys.required_arguments.len() > COMPLETE_GROUPS.len());
    let missing: Vec<_> = keys
        .required_arguments
        .iter()
        .filter(|(own, shared)| !german.contains(own) && !german.contains(shared))
        .collect();
    assert!(missing.is_empty(), "no German argument help for {missing:?}");
    let unknown: Vec<_> = german.difference(&keys.known).collect();
    assert!(unknown.is_empty(), "German help without a command: {unknown:?}");
    translated(Cli::command(), "", &german_texts().unwrap()).debug_assert();
}

#[test]
fn the_locale_variables_choose_the_language_in_posix_order() {
    let of = |pairs: &[(&str, &str)]| {
        language_of(|name| {
            pairs.iter().find(|(known, _)| *known == name).map(|(_, value)| (*value).to_owned())
        })
    };
    assert_eq!(of(&[]), Language::English);
    assert_eq!(of(&[("LANG", GERMAN_LOCALE)]), Language::German);
    assert_eq!(of(&[("LANG", "de")]), Language::German);
    assert_eq!(of(&[("LANG", "den_XX")]), Language::English);
    assert_eq!(of(&[("LC_ALL", ""), ("LC_MESSAGES", "de_AT")]), Language::German);
    assert_eq!(of(&[("LC_ALL", ENGLISH_LOCALE), ("LANG", GERMAN_LOCALE)]), Language::English);
}

fn run(repository: &Path, locale: &str, arguments: &[&str], input: &str) -> (Vec<u8>, Vec<u8>) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .env("LC_ALL", locale)
        .arg("--repo")
        .arg(repository)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    (output.stdout, output.stderr)
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

#[test]
fn results_help_and_errors_follow_the_locale() {
    let fixture = common::repository();
    let shown = |locale, arguments: &[&str]| {
        let (stdout, stderr) = run(&fixture.path, locale, arguments, "");
        (text(stdout), text(stderr))
    };
    assert!(shown(GERMAN_LOCALE, &["tag", "create", "eins"]).0.starts_with("Tag eins bei "));
    assert!(shown(ENGLISH_LOCALE, &["tag", "create", "two"]).0.starts_with("Created tag two at "));
    assert!(shown(GERMAN_LOCALE, &["status", "--help"]).0.contains("Stand des Arbeitsbaums"));
    assert!(shown(ENGLISH_LOCALE, &["status", "--help"]).0.contains("Show the working tree"));
    let german_help = shown(GERMAN_LOCALE, &["status", "--help"]).0;
    assert!(german_help.contains("Aufruf: ") && german_help.contains("\nOptionen:\n"));
    assert!(shown(GERMAN_LOCALE, &["checkout", "missing"]).1.contains("Fehler: "));
    assert!(shown(ENGLISH_LOCALE, &["checkout", "missing"]).1.contains("error: "));
    let refused = shown(GERMAN_LOCALE, &["status", "--nope"]).1;
    assert!(refused.contains("Fehler: unerwartetes Argument '--nope'"), "{refused}");
}

#[test]
fn machine_output_and_mcp_stay_english_in_a_german_locale() {
    let fixture = common::repository();
    let listing = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n";
    for (arguments, input) in [
        (vec!["mcp"], listing),
        (vec!["status", "--short"], ""),
        (vec!["log", "--oneline"], ""),
        (vec!["tag", "list", "--json"], ""),
        (vec!["checkout", "missing", "--json"], ""),
        (vec!["status", "--help", "--json"], ""),
    ] {
        let german = run(&fixture.path, GERMAN_LOCALE, &arguments, input);
        let english = run(&fixture.path, ENGLISH_LOCALE, &arguments, input);
        assert_eq!(german.0, english.0, "{arguments:?}");
    }
    let (tools, _) = run(&fixture.path, GERMAN_LOCALE, &["mcp"], listing);
    assert!(text(tools).contains("Show the working tree status"));
}
