use clap::Parser;
use gitvane_cli::{Cli, Command};

const SHALLOW_ARGUMENTS: [&str; 6] =
    ["gv", "clone", "local", "https://github.com/o/r.git", "/tmp/dest", "--depth=shallow"];

#[test]
fn clone_accepts_a_shallow_or_full_depth_and_refuses_anything_else() {
    assert!(Cli::try_parse_from(SHALLOW_ARGUMENTS).is_ok());
    assert!(
        Cli::try_parse_from(["gv", "clone", "local", "https://github.com/o/r.git", "/tmp/dest"])
            .is_ok()
    );
    assert!(
        Cli::try_parse_from([
            "gv",
            "clone",
            "local",
            "https://github.com/o/r.git",
            "/tmp/dest",
            "--depth",
            "deep"
        ])
        .is_err()
    );
}

#[test]
fn forge_repos_parses_search_owner_account_and_page() {
    let cli = Cli::try_parse_from([
        "gv",
        "forge",
        "repos",
        "--account",
        "conn",
        "--search",
        "tool",
        "--owner",
        "org",
        "--page",
        "2",
        "--json",
    ])
    .unwrap();
    assert!(matches!(cli.command, Command::Forge { .. }));
    assert!(Cli::try_parse_from(["gv", "forge", "repos", "--page", "x"]).is_err());
}
