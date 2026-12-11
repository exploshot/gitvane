use std::path::Path;
use std::process::Command as ProcessCommand;

const GLOBAL_ONLY_KEY: &str = "app.diffLayout";
const GLOBAL_ONLY_VALUE: &str = "split";
const UNKNOWN_KEY_MESSAGE: &str = "validation rejected input: unknown settings key";

const SCOPED_ROUNDS: [(&str, &str, &[&str]); 5] = [
    ("app.diffLayout", "split", &[]),
    ("repository.structuralMergeEnabled", "false", &["--repo"]),
    ("repository.pullRequests.automaticSync", "false", &["--repo"]),
    ("repository.git.fetch.prune", "true", &["--repo"]),
    ("repository.git.fetch.tags", "false", &["--repo"]),
];

fn run(data: &Path, repository: &Path, scoped: bool, args: &[&str]) -> std::process::Output {
    let mut command = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"));
    command.args(args).arg("--json").env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data);
    if scoped {
        command.arg("--repo").arg(repository);
    }
    command.output().expect("run gv")
}

fn json(output: &std::process::Output) -> serde_json::Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("JSON output")
}

#[test]
fn settings_show_and_set_round_trip_in_both_scopes_and_path_prints_the_file() {
    let data = tempfile::tempdir().expect("data");
    let repository = tempfile::tempdir().expect("repository");
    git2::Repository::init(repository.path()).expect("init");
    for (key, value, flags) in SCOPED_ROUNDS {
        let scoped = !flags.is_empty();
        json(&run(data.path(), repository.path(), scoped, &["settings", "set", key, value]));
        let got = json(&run(data.path(), repository.path(), scoped, &["settings", "get", key]));
        assert_eq!(got["result"].to_string().trim_matches('"'), value);
        let shown = json(&run(data.path(), repository.path(), scoped, &["settings", "show"]));
        assert!(shown["result"].to_string().contains(value));
    }
    let global = json(&run(data.path(), repository.path(), false, &["settings", "path"]));
    let repo = json(&run(data.path(), repository.path(), true, &["settings", "path"]));
    let global_path = global["result"].as_str().expect("global path");
    let repo_path = repo["result"].as_str().expect("repository path");
    assert!(Path::new(global_path).is_file());
    assert!(Path::new(repo_path).is_file());
    assert_ne!(global_path, repo_path);
}

#[test]
fn every_repository_scope_descriptor_is_listed_as_a_repository_key() {
    let expected = shared_types::settings_schema::SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| {
            descriptor.scope == shared_types::settings_schema::SettingScope::Repository
        })
        .count();
    let repository_keys: Vec<String> = gitvane_cli::commands::repo::settings_key_names()
        .filter(|key| key.starts_with("repository."))
        .collect();
    assert!(expected >= SCOPED_ROUNDS.len() - 1, "repository descriptor population: {expected}");
    assert_eq!(repository_keys.len(), expected);
    for (key, _, flags) in SCOPED_ROUNDS.iter().filter(|(_, _, flags)| !flags.is_empty()) {
        assert!(repository_keys.iter().any(|name| name == *key), "{key} {flags:?}");
    }
}

#[test]
fn a_global_only_key_under_repo_is_refused_and_writes_nothing() {
    let data = tempfile::tempdir().expect("data");
    let repository = tempfile::tempdir().expect("repository");
    git2::Repository::init(repository.path()).expect("init");
    let before = json(&run(data.path(), repository.path(), true, &["settings", "show"]));
    for args in [
        vec!["settings", "set", GLOBAL_ONLY_KEY, GLOBAL_ONLY_VALUE],
        vec!["settings", "get", GLOBAL_ONLY_KEY],
    ] {
        let refused = run(data.path(), repository.path(), true, &args);
        assert!(!refused.status.success());
        let reply: serde_json::Value =
            serde_json::from_slice(&refused.stdout).expect("failure reply");
        assert_eq!(reply["status"], "failure", "{reply}");
        assert_eq!(reply["code"], "validation", "{reply}");
        assert_eq!(reply["class"], "invalid_input", "{reply}");
        assert_eq!(reply["message"], UNKNOWN_KEY_MESSAGE, "{reply}");
    }
    let after = json(&run(data.path(), repository.path(), true, &["settings", "show"]));
    assert_eq!(after["result"], before["result"]);
    let global =
        json(&run(data.path(), repository.path(), false, &["settings", "get", GLOBAL_ONLY_KEY]));
    assert_ne!(global["result"], GLOBAL_ONLY_VALUE);
}

#[test]
fn unset_repository_toggles_show_their_descriptor_default_and_explicit_false_survives() {
    use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingKind};
    let toggles: Vec<(&str, bool)> = SETTING_DESCRIPTORS
        .iter()
        .filter_map(|descriptor| match descriptor.kind {
            SettingKind::RepositoryToggle { default } => Some((descriptor.id.key(), default)),
            _ => None,
        })
        .collect();
    assert!(toggles.len() >= SCOPED_ROUNDS.len(), "toggle population: {}", toggles.len());
    assert!(toggles.iter().any(|(_, default)| *default));
    let data = tempfile::tempdir().expect("data");
    let repository = tempfile::tempdir().expect("repository");
    git2::Repository::init(repository.path()).expect("init");
    let pointer = |key: &str| format!("/result/repository/{}", key.replace('.', "/"));
    let unset = json(&run(data.path(), repository.path(), true, &["settings", "show"]));
    for (key, default) in &toggles {
        assert_eq!(unset.pointer(&pointer(key)), Some(&serde_json::Value::Bool(*default)), "{key}");
    }
    for (key, _) in &toggles {
        let name = format!("repository.{key}");
        json(&run(data.path(), repository.path(), true, &["settings", "set", &name, "false"]));
    }
    let explicit = json(&run(data.path(), repository.path(), true, &["settings", "show"]));
    for (key, _) in &toggles {
        assert_eq!(explicit.pointer(&pointer(key)), Some(&serde_json::Value::Bool(false)), "{key}");
    }
}
