use clap::{Command as ClapCommand, CommandFactory, Parser};
use gitvane_cli::commands::team_document::TeamDocumentCommand;
use gitvane_cli::{Cli, Command};
use std::collections::BTreeSet;

struct Globals {
    ids: BTreeSet<String>,
    longs: BTreeSet<String>,
}

#[derive(Default)]
struct Walk {
    commands: BTreeSet<String>,
    arguments: usize,
    clashes: Vec<String>,
}

fn visit(command: &ClapCommand, path: &str, globals: &Globals, walk: &mut Walk) {
    for subcommand in command.get_subcommands() {
        let path = format!("{path} {}", subcommand.get_name());
        for argument in subcommand.get_arguments() {
            walk.arguments += 1;
            let id = argument.get_id().as_str();
            if globals.ids.contains(id)
                || argument.get_long().is_some_and(|long| globals.longs.contains(long))
            {
                walk.clashes.push(format!("{path}: {id}"));
            }
        }
        visit(subcommand, &path, globals, walk);
        walk.commands.insert(path);
    }
}

#[test]
fn no_subcommand_argument_shadows_a_global_argument() {
    let root = Cli::command();
    let global_arguments: Vec<_> =
        root.get_arguments().filter(|argument| argument.is_global_set()).collect();
    let globals = Globals {
        ids: global_arguments.iter().map(|argument| argument.get_id().to_string()).collect(),
        longs: global_arguments
            .iter()
            .filter_map(|argument| argument.get_long().map(str::to_owned))
            .collect(),
    };
    assert!(!globals.ids.is_empty());
    assert!(!globals.longs.is_empty());

    let mut walk = Walk::default();
    visit(&root, root.get_name(), &globals, &mut walk);

    assert!(walk.commands.len() > root.get_subcommands().count());
    assert!(walk.arguments > 0);
    assert!(walk.clashes.is_empty(), "{:?}", walk.clashes);
}

#[test]
fn team_document_sync_parses_its_remote_option() {
    let parsed =
        Cli::try_parse_from(["gv", "team-document", "sync", "notes", "--on-remote", "upstream"])
            .unwrap();
    assert!(matches!(
        parsed.command,
        Command::TeamDocument { command: TeamDocumentCommand::Sync { document, on_remote, .. } }
            if document == "notes" && on_remote == "upstream"
    ));
    assert_eq!(parsed.global.remote, None);
}
