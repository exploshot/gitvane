use shared_types::{address_without_secrets, resolve_address, resolve_recorded};

const RESOLVED: [(&str, &str, &str); 9] = [
    ("https://host.test/org/app.git", "../lib.git", "https://host.test/org/lib.git"),
    ("https://host.test/org/app.git", "./lib.git", "https://host.test/org/app.git/lib.git"),
    ("https://host.test/org/app.git/", "../../other/lib.git", "https://host.test/other/lib.git"),
    ("ssh://git@host.test:2222/org/app.git", "../lib.git", "ssh://git@host.test:2222/org/lib.git"),
    ("git@host.test:org/app.git", "../lib.git", "git@host.test:org/lib.git"),
    ("git@host.test:app.git", "../lib.git", "git@host.test:lib.git"),
    ("git@host.test:/srv/app.git", "../lib.git", "git@host.test:/srv/lib.git"),
    ("/srv/repos/app.git", "../lib.git", "/srv/repos/lib.git"),
    ("/srv/repos/app.git", "./../lib.git", "/srv/repos/lib.git"),
];

const REFUSED: [(&str, &str); 7] = [
    ("https://host.test/app.git", "../../lib.git"),
    ("https://host.test/org/app.git", "../.."),
    ("https://host.test/org/app.git", "../x/../lib.git"),
    ("git@host.test:app.git", "../../lib.git"),
    ("/app.git", "../../lib.git"),
    ("http://host.test/org/app.git", "../lib.git"),
    ("https://host.test/org/app.git", "../lib.git\n"),
];

const RECORDED_ONLY: [(&str, &str); 5] = [
    ("git@host.test:~user/app", "git@host.test:~user/lib"),
    ("git@[::1]:org/app", "git@[::1]:org/lib"),
    ("https://[::1]/org/app", "https://[::1]/org/lib"),
    ("https://host.test/gr\u{fc}n/app", "https://host.test/gr\u{fc}n/lib"),
    ("http://host.test/org/app", "http://host.test/org/lib"),
];

const SECRETS: [(&str, &str); 5] = [
    ("https://host.test/a.git?token=x", "https://host.test/a.git"),
    ("https://user:token@host.test/a.git", "https://host.test/a.git"),
    ("https://token@host.test/a.git", "https://host.test/a.git"),
    ("ssh://git:password@host.test/a.git", "ssh://git@host.test/a.git"),
    ("git@host.test:a.git", "git@host.test:a.git"),
];

#[test]
fn relative_addresses_resolve_against_the_remote() {
    for (base, written, expected) in RESOLVED {
        let resolved = resolve_address(Some(base), written).unwrap();
        assert_eq!(resolved.as_str(), expected, "{base} {written}");
    }
}

#[test]
fn relative_addresses_that_climb_or_cannot_be_used_are_refused() {
    for (base, written) in REFUSED {
        assert!(resolve_address(Some(base), written).is_err(), "{base} {written}");
    }
    assert!(resolve_address(None, "../lib.git").is_err());
}

#[test]
fn a_recorded_address_keeps_what_the_typed_form_refuses() {
    for (base, expected) in RECORDED_ONLY {
        assert_eq!(resolve_recorded(Some(base), "../lib").unwrap(), expected);
        assert!(resolve_address(Some(base), "../lib").is_err(), "{base}");
    }
}

#[test]
fn a_remote_address_loses_its_secrets() {
    for (written, expected) in SECRETS {
        assert_eq!(address_without_secrets(written), expected);
    }
}
