#![cfg(unix)]

use providers_remote::{
    MAX_SSH_CONFIG_FILE_BYTES, MAX_SSH_CONFIG_INCLUDE_DEPTH, MAX_SSH_CONFIG_INCLUDE_FILES,
    MAX_SSH_CONFIG_LINE_BYTES, list_ssh_config_hosts_at,
};
use shared_errors::SshConfigError;
use shared_types::remote_connect::{HOST_BYTES, MAX_SSH_CONFIG_HOSTS};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

fn write_config(home: &Path, contents: &str) {
    let ssh_dir = home.join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::write(ssh_dir.join("config"), contents).unwrap();
}

fn assert_non_regular_file_returns_promptly(home: &Path) {
    let home = home.to_path_buf();
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        sender.send(list_ssh_config_hosts_at(&home)).unwrap();
    });
    let outcome = receiver.recv_timeout(Duration::from_secs(3));

    match outcome {
        Ok(Err(SshConfigError::NonRegularFile)) => {}
        Ok(other) => panic!("expected SshConfigError::NonRegularFile, got {other:?}"),
        Err(error) => panic!("config reader blocked on a non-regular file: {error:?}"),
    }
    reader.join().unwrap();
}

#[test]
fn parses_a_realistic_multi_host_config() {
    let root = tempfile::tempdir().unwrap();
    let fixture = [
        ("staging", "staging.example.test", "deploy0", 2200u16),
        ("prod-app", "prod-app.example.test", "deploy1", 2201u16),
        ("build-box", "build-box.example.test", "deploy2", 2202u16),
    ];
    let mut config = String::new();
    for (alias, hostname, user, port) in fixture {
        config.push_str(&format!(
            "Host {alias}\n  HostName {hostname}\n  User {user}\n  Port {port}\n  IdentityFile ~/.ssh/id_{alias}\n\n"
        ));
    }
    write_config(root.path(), &config);

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(fixture.len(), result.hosts.len());
    for (alias, hostname, user, port) in fixture {
        let host = result
            .hosts
            .iter()
            .find(|host| host.alias == alias)
            .unwrap_or_else(|| panic!("missing host for alias {alias}"));
        assert_eq!(host.hostname, Some(hostname.to_owned()));
        assert_eq!(host.user, Some(user.to_owned()));
        assert_eq!(host.port, Some(port));
    }
}

#[test]
fn pattern_only_and_wildcard_stanzas_are_excluded() {
    let root = tempfile::tempdir().unwrap();
    let stanzas: Vec<(Vec<&str>, &str)> = vec![
        (vec!["*"], "wildcard.example.test"),
        (vec!["db-*"], "glob.example.test"),
        (vec!["jump-only", "!skip"], "partial.example.test"),
        (vec!["clean-host"], "clean.example.test"),
    ];
    let mut config = String::new();
    for (patterns, hostname) in &stanzas {
        config.push_str(&format!("Host {}\n  HostName {hostname}\n\n", patterns.join(" ")));
    }
    write_config(root.path(), &config);

    let total_patterns: usize = stanzas.iter().map(|(patterns, _)| patterns.len()).sum();
    let expected_aliases: Vec<&str> = stanzas
        .iter()
        .flat_map(|(patterns, _)| patterns.iter().copied())
        .filter(|pattern| {
            !pattern.contains('*') && !pattern.contains('?') && !pattern.starts_with('!')
        })
        .collect();
    let excluded_pattern_count = total_patterns - expected_aliases.len();
    assert!(excluded_pattern_count >= 3, "fixture must exercise at least 3 exclusions");

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(expected_aliases.len(), result.hosts.len());
    for alias in expected_aliases {
        assert!(
            result.hosts.iter().any(|host| host.alias == alias),
            "expected alias {alias} to survive exclusion filtering"
        );
    }
}

#[test]
fn literal_aliases_matching_stanza_negations_are_excluded() {
    let root = tempfile::tempdir().unwrap();
    write_config(
        root.path(),
        "Host foo !foo\n  HostName exact.example.test\n\
         Host Foo !fOO\n  HostName case-insensitive.example.test\n\
         Host bar !ba*\n  HostName wildcard.example.test\n\
         Host visible !hidden\n  HostName visible.example.test\n",
    );

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 1);
    assert_eq!(result.hosts[0].alias, "visible");
}

#[test]
fn match_block_directives_are_not_attributed_to_the_preceding_host() {
    let root = tempfile::tempdir().unwrap();
    write_config(
        root.path(),
        "Host build-box\n  HostName build-box.example.test\n\nMatch host anything\n  User matched-user\n",
    );

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 1);
    assert_eq!(result.hosts[0].alias, "build-box");
    assert_eq!(result.hosts[0].user, None);
}

#[test]
fn first_directive_value_wins_within_a_stanza() {
    let root = tempfile::tempdir().unwrap();
    write_config(
        root.path(),
        "Host dup\n  HostName first.example.test\n  HostName second.example.test\n  Port 10\n  Port 20\n",
    );

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 1);
    assert_eq!(result.hosts[0].hostname, Some("first.example.test".to_owned()));
    assert_eq!(result.hosts[0].port, Some(10));
}

#[test]
fn keywords_are_case_insensitive() {
    let root = tempfile::tempdir().unwrap();
    write_config(
        root.path(),
        "HOST ci-host\n  hostname ci.example.test\n  USER ci-user\n  PoRt 2222\n",
    );

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 1);
    assert_eq!(result.hosts[0].alias, "ci-host");
    assert_eq!(result.hosts[0].hostname, Some("ci.example.test".to_owned()));
    assert_eq!(result.hosts[0].user, Some("ci-user".to_owned()));
    assert_eq!(result.hosts[0].port, Some(2222));
}

#[test]
fn a_host_with_an_oversized_hostname_is_skipped_not_the_whole_file() {
    let root = tempfile::tempdir().unwrap();
    let oversized = "h".repeat(HOST_BYTES + 1);
    let config =
        format!("Host bad\n  HostName {oversized}\n\nHost good\n  HostName good.example.test\n");
    write_config(root.path(), &config);

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 1);
    assert_eq!(result.hosts[0].alias, "good");
}

#[test]
fn a_malformed_port_value_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    write_config(root.path(), "Host broken\n  HostName broken.example.test\n  Port not-a-number\n");

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::Malformed { line, reason }) => {
            assert_eq!(line, 3);
            assert_eq!(reason, "Port is not a number");
        }
        other => panic!("expected SshConfigError::Malformed, got {other:?}"),
    }
}

#[test]
fn an_unterminated_quoted_value_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    write_config(root.path(), "Host \"unterminated\n");

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::Malformed { line, reason }) => {
            assert_eq!(line, 1);
            assert_eq!(reason, "unterminated quoted value");
        }
        other => panic!("expected SshConfigError::Malformed, got {other:?}"),
    }
}

#[test]
fn a_bare_host_directive_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    write_config(root.path(), "Host\n");

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::Malformed { line, reason }) => {
            assert_eq!(line, 1);
            assert_eq!(reason, "Host requires a pattern");
        }
        other => panic!("expected SshConfigError::Malformed, got {other:?}"),
    }
}

#[test]
fn absent_config_is_distinguishable_from_an_unreadable_config() {
    let absent_with_ssh_dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(absent_with_ssh_dir.path().join(".ssh")).unwrap();
    let empty = match list_ssh_config_hosts_at(absent_with_ssh_dir.path()) {
        Ok(hosts) => hosts,
        Err(error) => panic!("expected an absent config to succeed empty, got {error:?}"),
    };
    assert_eq!(empty.hosts.len(), 0);

    let absent_without_ssh_dir = tempfile::tempdir().unwrap();
    let empty_no_dir = match list_ssh_config_hosts_at(absent_without_ssh_dir.path()) {
        Ok(hosts) => hosts,
        Err(error) => panic!("expected a missing ssh directory to succeed empty, got {error:?}"),
    };
    assert_eq!(empty_no_dir.hosts.len(), 0);

    let malformed_root = tempfile::tempdir().unwrap();
    write_config(malformed_root.path(), "Host broken\n  Port nope\n");
    let malformed = list_ssh_config_hosts_at(malformed_root.path());
    assert!(
        matches!(malformed, Err(SshConfigError::Malformed { .. })),
        "expected the malformed config to fail typed, got {malformed:?}"
    );
}

#[test]
fn more_hosts_than_the_limit_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let mut config = String::new();
    for index in 0..=MAX_SSH_CONFIG_HOSTS {
        config.push_str(&format!("Host h{index}\n"));
    }
    assert!(config.matches("Host ").count() > MAX_SSH_CONFIG_HOSTS);
    write_config(root.path(), &config);

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::TooManyHosts { maximum }) => assert_eq!(maximum, MAX_SSH_CONFIG_HOSTS),
        other => panic!("expected SshConfigError::TooManyHosts, got {other:?}"),
    }
}

#[test]
fn a_config_file_larger_than_the_size_limit_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let line = format!("#{}\n", "p".repeat(120));
    let repeats = MAX_SSH_CONFIG_FILE_BYTES / line.len() + 8;
    let config = line.repeat(repeats);
    assert!(config.len() > MAX_SSH_CONFIG_FILE_BYTES);
    write_config(root.path(), &config);

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::TooLarge { maximum }) => assert_eq!(maximum, MAX_SSH_CONFIG_FILE_BYTES),
        other => panic!("expected SshConfigError::TooLarge, got {other:?}"),
    }
}

#[test]
fn an_oversized_config_is_rejected_while_the_writer_remains_open() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    let config = ssh_dir.join("config");
    let mut writer =
        fs::OpenOptions::new().write(true).create(true).truncate(true).open(&config).unwrap();
    writer.write_all(&vec![b'#'; MAX_SSH_CONFIG_FILE_BYTES]).unwrap();
    writer.write_all(b"#").unwrap();

    let home = root.path().to_path_buf();
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        sender.send(list_ssh_config_hosts_at(&home)).unwrap();
    });
    let outcome = receiver.recv_timeout(Duration::from_secs(3));

    match outcome {
        Ok(Err(SshConfigError::TooLarge { maximum })) => {
            assert_eq!(maximum, MAX_SSH_CONFIG_FILE_BYTES)
        }
        Ok(other) => panic!("expected capped TooLarge before writer close, got {other:?}"),
        Err(error) => panic!("config reader waited for writer close after limit: {error:?}"),
    }
    drop(writer);
    reader.join().unwrap();
}

#[test]
fn config_and_included_fifos_without_writers_are_rejected_before_open() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    let config = ssh_dir.join("config");
    let status = Command::new("mkfifo").arg(&config).status().unwrap();
    assert!(status.success());
    assert_non_regular_file_returns_promptly(root.path());

    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    let included = ssh_dir.join("included.conf");
    let status = Command::new("mkfifo").arg(&included).status().unwrap();
    assert!(status.success());
    write_config(root.path(), "Include included.conf\n");

    assert_non_regular_file_returns_promptly(root.path());
}

#[test]
fn a_line_longer_than_the_limit_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let long_comment = format!("#{}\n", "x".repeat(MAX_SSH_CONFIG_LINE_BYTES + 10));
    assert!(long_comment.trim_end_matches('\n').len() > MAX_SSH_CONFIG_LINE_BYTES);
    write_config(root.path(), &long_comment);

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::LineTooLong { maximum, .. }) => {
            assert_eq!(maximum, MAX_SSH_CONFIG_LINE_BYTES)
        }
        other => panic!("expected SshConfigError::LineTooLong, got {other:?}"),
    }
}

#[test]
fn literal_include_is_followed_and_contributes_hosts() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::write(
        ssh_dir.join("extra.conf"),
        "Host included-host\n  HostName included.example.test\n  User svc\n  Port 2201\n",
    )
    .unwrap();
    write_config(
        root.path(),
        "Host root-host\n  HostName root.example.test\n\nInclude extra.conf\n",
    );

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 2);
    let included = result.hosts.iter().find(|host| host.alias == "included-host").unwrap();
    assert_eq!(included.hostname, Some("included.example.test".to_owned()));
    assert_eq!(included.user, Some("svc".to_owned()));
    assert_eq!(included.port, Some(2201));
}

#[test]
fn host_scoped_include_keeps_the_active_host_context() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::write(ssh_dir.join("fields.conf"), "HostName scoped.example.test\nUser included-user\n")
        .unwrap();
    write_config(root.path(), "Host scoped\n  Include fields.conf\n  Port 2222\n");

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 1);
    assert_eq!(result.hosts[0].alias, "scoped");
    assert_eq!(result.hosts[0].hostname, Some("scoped.example.test".to_owned()));
    assert_eq!(result.hosts[0].user, Some("included-user".to_owned()));
    assert_eq!(result.hosts[0].port, Some(2222));
}

#[test]
fn tilde_relative_include_resolves_against_the_provided_home() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(ssh_dir.join("more")).unwrap();
    fs::write(
        ssh_dir.join("more").join("tilde.conf"),
        "Host tilde-host\n  HostName tilde.example.test\n",
    )
    .unwrap();
    write_config(root.path(), "Include ~/.ssh/more/tilde.conf\n");

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 1);
    assert_eq!(result.hosts[0].alias, "tilde-host");
}

#[test]
fn glob_include_patterns_are_not_expanded() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(ssh_dir.join("conf.d")).unwrap();
    fs::write(
        ssh_dir.join("conf.d").join("hidden.conf"),
        "Host hidden\n  HostName hidden.example.test\n",
    )
    .unwrap();
    write_config(
        root.path(),
        "Host clean\n  HostName clean.example.test\n\nInclude conf.d/*.conf\n",
    );

    let result = list_ssh_config_hosts_at(root.path()).unwrap();
    assert_eq!(result.hosts.len(), 1);
    assert_eq!(result.hosts[0].alias, "clean");
}

#[test]
fn an_include_that_escapes_the_ssh_directory_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(
        outside.path().join("secrets.conf"),
        "Host outside\n  HostName outside.example.test\n",
    )
    .unwrap();
    write_config(
        root.path(),
        &format!("Include {}\n", outside.path().join("secrets.conf").display()),
    );

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::IncludeEscapesSshDirectory { line }) => assert_eq!(line, 1),
        other => panic!("expected SshConfigError::IncludeEscapesSshDirectory, got {other:?}"),
    }
}

#[test]
fn an_include_cycle_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::write(ssh_dir.join("a.conf"), "Include b.conf\nHost a-host\n  HostName a.example.test\n")
        .unwrap();
    fs::write(ssh_dir.join("b.conf"), "Include a.conf\nHost b-host\n  HostName b.example.test\n")
        .unwrap();
    write_config(root.path(), "Include a.conf\n");

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::IncludeCycle { .. }) => {}
        other => panic!("expected SshConfigError::IncludeCycle, got {other:?}"),
    }
}

#[test]
fn include_depth_beyond_the_limit_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    for level in 1..=MAX_SSH_CONFIG_INCLUDE_DEPTH {
        let next = level + 1;
        fs::write(
            ssh_dir.join(format!("level{level}.conf")),
            format!(
                "Include level{next}.conf\nHost lvl{level}\n  HostName h{level}.example.test\n"
            ),
        )
        .unwrap();
    }
    write_config(root.path(), "Include level1.conf\n");

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::IncludeDepthExceeded { maximum, .. }) => {
            assert_eq!(maximum, MAX_SSH_CONFIG_INCLUDE_DEPTH)
        }
        other => panic!("expected SshConfigError::IncludeDepthExceeded, got {other:?}"),
    }
}

#[test]
fn more_included_files_than_the_limit_fails_with_a_typed_error() {
    let root = tempfile::tempdir().unwrap();
    let ssh_dir = root.path().join(".ssh");
    fs::create_dir_all(&ssh_dir).unwrap();
    let mut config = String::new();
    for index in 0..=MAX_SSH_CONFIG_INCLUDE_FILES {
        let name = format!("extra{index}.conf");
        fs::write(
            ssh_dir.join(&name),
            format!("Host inc{index}\n  HostName h{index}.example.test\n"),
        )
        .unwrap();
        config.push_str(&format!("Include {name}\n"));
    }
    assert!(config.matches("Include ").count() > MAX_SSH_CONFIG_INCLUDE_FILES);
    write_config(root.path(), &config);

    match list_ssh_config_hosts_at(root.path()) {
        Err(SshConfigError::TooManyIncludes { maximum }) => {
            assert_eq!(maximum, MAX_SSH_CONFIG_INCLUDE_FILES)
        }
        other => panic!("expected SshConfigError::TooManyIncludes, got {other:?}"),
    }
}

#[test]
fn a_relative_home_directory_is_refused() {
    let error = match list_ssh_config_hosts_at(Path::new("relative/home")) {
        Err(error) => error,
        Ok(hosts) => {
            panic!("expected a relative home to be refused, parsed {} hosts", hosts.hosts.len())
        }
    };
    assert!(matches!(error, SshConfigError::HomeUnresolved), "got {error:?}");
}
