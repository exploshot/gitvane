use super::{GitCredential, RemoteIdentity, RemoteScheme, SecretBytes, split_scp_address};

#[test]
fn basic_authorization_encodes_user_and_password() {
    let credential = GitCredential::UserPassPlaintext {
        username: "ada".to_owned(),
        secret: SecretBytes::from(b"s3cret".to_vec()),
    };
    let header = credential.basic_authorization().unwrap();
    assert_eq!(header.as_ascii(), b"Basic YWRhOnMzY3JldA==");
    assert_eq!(format!("{header:?}"), "SecretHeader(<redacted>)");
}

#[test]
fn only_user_pass_plaintext_yields_an_authorization_header() {
    assert!(GitCredential::DefaultHelper.basic_authorization().is_err());
    assert!(GitCredential::Username { username: "ada".to_owned() }.basic_authorization().is_err());
    assert!(GitCredential::SshAgent { username: "ada".to_owned() }.basic_authorization().is_err());
}

#[test]
fn an_ssh_address_of_git_lfs_may_name_an_ipv6_host() {
    let accepted = [
        ("git@[fd00::5]:team/files.git", "fd00::5", 22),
        ("[::1]:files.git", "::1", 22),
        ("ssh://git@[FD00::5]:2222/files.git", "fd00::5", 2222),
        ("ssh://[::1]/files.git", "::1", 22),
        ("git@forge.example.test:team/[::1]:files.git", "forge.example.test", 22),
        ("ssh://forge.example.test/a@[::1]/files.git", "forge.example.test", 22),
    ];
    for (url, host, port) in accepted {
        let expected = RemoteIdentity::new(RemoteScheme::Ssh, host.to_owned(), port);
        assert_eq!(RemoteIdentity::of_ssh_remote(url).unwrap(), expected, "{url}");
    }
    let refused = [
        "https://[::1]/files.git",
        "git@[forge.example.test]:files.git",
        "git@[::1]files.git",
        "ssh://git@[::1]x:22/files.git",
        "ssh://git@[::1]:99999/files.git",
        "ssh://[::1]@[::1]/files.git",
        "git@[::1]:files\n.git",
    ];
    for url in refused {
        assert!(RemoteIdentity::of_ssh_remote(url).is_err(), "{url}");
    }
    let addresses = [
        ("git@[fd00::5]:team/files.git", Some(("git@[fd00::5]", "team/files.git"))),
        ("git@forge.example.test:a/[b]:c", Some(("git@forge.example.test", "a/[b]:c"))),
        ("git@[fd00::5]team", None),
    ];
    for (url, expected) in addresses {
        assert_eq!(split_scp_address(url), expected, "{url}");
    }
}
