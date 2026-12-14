use clap::Parser;
use gitvane_cli::commands::account::{AccountCommand, ModelAccountCommand, ModelToolArg};
use gitvane_cli::{Cli, Command};

#[test]
fn model_account_verbs_parse() {
    let connect =
        Cli::try_parse_from(["gv", "account", "model", "connect", "claude"]).expect("connect");
    assert!(matches!(
        connect.command,
        Command::Account {
            command: AccountCommand::Model {
                command: ModelAccountCommand::Connect { tool: ModelToolArg::Claude }
            }
        }
    ));
    let connect_codex =
        Cli::try_parse_from(["gv", "account", "model", "connect", "codex"]).expect("codex");
    assert!(matches!(
        connect_codex.command,
        Command::Account {
            command: AccountCommand::Model {
                command: ModelAccountCommand::Connect { tool: ModelToolArg::Codex }
            }
        }
    ));
    for verb in ["login", "remove"] {
        let parsed = Cli::try_parse_from(["gv", "account", "model", verb, "account-id"]);
        assert!(parsed.is_ok(), "{verb}");
    }
    for verb in ["enable", "disable"] {
        assert!(Cli::try_parse_from(["gv", "account", "model", verb, "account-id"]).is_ok());
    }
    assert!(
        Cli::try_parse_from(["gv", "account", "model", "rename", "account-id", "Personal"]).is_ok()
    );
    assert!(
        Cli::try_parse_from(["gv", "account", "model", "concurrency", "account-id", "2"]).is_ok()
    );
    assert!(Cli::try_parse_from(["gv", "account", "model", "reorder", "first", "second"]).is_ok());
    let list = Cli::try_parse_from(["gv", "account", "model", "list"]).expect("list");
    assert!(matches!(
        list.command,
        Command::Account { command: AccountCommand::Model { command: ModelAccountCommand::List } }
    ));
    assert!(
        Cli::try_parse_from([
            "gv",
            "account",
            "model",
            "api-key",
            "codex",
            "Work",
            "keychain:work"
        ])
        .is_ok()
    );
    assert!(
        Cli::try_parse_from([
            "gv",
            "account",
            "model",
            "local",
            "claude",
            "Local",
            "https://localhost:11434"
        ])
        .is_ok()
    );
}

#[test]
fn gitvane_account_verbs_parse() {
    for verb in ["connect", "status", "disconnect"] {
        let parsed = Cli::try_parse_from(["gv", "account", "gitvane", verb]).expect(verb);
        assert!(matches!(
            parsed.command,
            Command::Account { command: AccountCommand::Gitvane { .. } }
        ));
    }
}
