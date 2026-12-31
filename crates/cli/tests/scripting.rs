use crate::common;

use common::{gv_in, json_in};

#[test]
fn config_sets_reads_and_unsets_one_value_of_the_repository_file() {
    let fixture = common::repository();
    let key = "gitvane.scripttest";

    assert!(gv_in(&fixture.path, ["config", "set", key, "-one"]).status.success());
    let shown = gv_in(&fixture.path, ["config", "get", key]);
    assert!(shown.status.success());
    assert_eq!(shown.stdout, b"-one\n");
    let local = git2::Config::open(&fixture.repo.path().join("config")).unwrap();
    assert_eq!(local.get_string(key).unwrap(), "-one");

    assert!(gv_in(&fixture.path, ["config", "unset", key]).status.success());
    for arguments in [["config", "get", key], ["config", "unset", key]] {
        let absent = gv_in(&fixture.path, arguments);
        assert_eq!(absent.status.code(), Some(1), "{arguments:?}");
        assert!(absent.stdout.is_empty(), "{arguments:?}");
    }
}

#[test]
fn rev_parse_names_the_working_tree_and_git_directories_of_a_linked_worktree() {
    let fixture = common::repository();
    let linked = fixture.temp.path().join("linked");
    fixture.repo.worktree("linked", &linked, None).unwrap();
    let common_directory = fixture.repo.path().canonicalize().unwrap();
    let own_directory = common_directory.join("worktrees").join("linked");
    let asked = [
        (vec!["--show-toplevel"], linked.canonicalize().unwrap()),
        (vec!["--git-common-dir"], common_directory.clone()),
        (vec!["--git-path", "HEAD"], own_directory.join("HEAD")),
        (vec!["--git-path", "refs/heads"], common_directory.join("refs/heads")),
        (vec!["--git-path", "hooks/pre-push"], common_directory.join("hooks/pre-push")),
    ];

    for (arguments, expected) in asked {
        let output = gv_in(&linked, [&["rev-parse"][..], &arguments].concat());
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let shown = String::from_utf8(output.stdout).unwrap();
        assert_eq!(shown, format!("{}\n", expected.display()), "{arguments:?}");
    }
    let (code, refused) = json_in(&linked, ["rev-parse", "--git-path", "../outside"]);
    assert_eq!(code, i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT), "{refused}");
}

#[test]
fn switch_create_makes_the_branch_at_the_start_point_and_checks_it_out() {
    let fixture = common::repository();

    let output = gv_in(&fixture.path, ["switch", "-c", "made", &fixture.head.to_string()]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let head = fixture.repo.head().unwrap();
    assert_eq!(head.shorthand().unwrap(), "made");
    assert_eq!(head.target(), Some(fixture.head));
}
