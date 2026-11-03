use clap::Parser;
use gitvane_cli::commands::programme::ProgrammeCommand;
use gitvane_cli::{Cli, Command};

#[test]
fn programme_ask_parses_options_and_revision() {
    let cli = Cli::try_parse_from([
        "gv",
        "programme",
        "ask",
        "programme-1",
        "GV-1",
        "--prompt",
        "Which path?",
        "--option",
        "Ship",
        "--option",
        "Wait",
        "--recommend",
        "2",
        "--revision",
        "3",
    ])
    .expect("parse programme ask");
    let Command::Programme {
        command: ProgrammeCommand::Ask { pr_key, options, recommend, revision, .. },
    } = cli.command
    else {
        panic!("expected programme ask");
    };
    assert_eq!(pr_key.as_deref(), Some("GV-1"));
    assert_eq!(options.len(), 2);
    assert_eq!(recommend, Some(2));
    assert_eq!(revision, 3);
}

#[test]
fn programme_answer_requires_question_hash() {
    assert!(
        Cli::try_parse_from([
            "gv",
            "programme",
            "answer",
            "programme-1",
            "GV-1",
            "question-1",
            "--option",
            "option-1",
            "--revision",
            "3",
        ])
        .is_err()
    );
}
