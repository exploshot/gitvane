use shared_types::remote_path::{is_valid_ssh_absolute_path, MAX_SSH_ABSOLUTE_PATH_BYTES};

#[test]
fn ssh_absolute_paths_share_the_strict_bootstrap_rule() {
    let valid = [
        "/a".to_owned(),
        "/srv/git/repo_1.git".to_owned(),
        format!("/{}", "a".repeat(MAX_SSH_ABSOLUTE_PATH_BYTES - 1)),
    ];
    assert_eq!(valid.len(), 3);
    for path in valid {
        assert!(is_valid_ssh_absolute_path(&path));
    }

    let invalid = [
        "/".to_owned(),
        "relative".to_owned(),
        "/srv//repo".to_owned(),
        "/srv/./repo".to_owned(),
        "/srv/../repo".to_owned(),
        "/srv/repo/".to_owned(),
        "/srv/repo name".to_owned(),
        "/srv/é".to_owned(),
        format!("/{}", "a".repeat(MAX_SSH_ABSOLUTE_PATH_BYTES)),
    ];
    assert_eq!(invalid.len(), 9);
    for path in invalid {
        assert!(!is_valid_ssh_absolute_path(&path));
    }
}
