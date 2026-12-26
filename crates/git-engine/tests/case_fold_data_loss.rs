#![cfg(unix)]

use std::path::Path;

#[cfg(target_os = "macos")]
use shared_errors::SwitchMutationRefusal;
use shared_errors::{Error, StashMutationRefusal};
use shared_types::StashSaveRequest;
use shared_types::{SwitchChangesChoice, SwitchWithChangesRequest};
use test_support::{git, write_file};

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let fixture = Self(tempfile::tempdir().expect("temporary repository"));
        git(fixture.path(), &["init", "-q", "-b", "main"]);
        git(fixture.path(), &["config", "user.name", "Test"]);
        git(fixture.path(), &["config", "user.email", "test@example.test"]);
        fixture
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn path_argument(&self) -> String {
        self.path().to_str().expect("UTF-8 repository").to_owned()
    }

    fn save_stash(&self) -> Result<shared_types::StashEntry, Error> {
        let request = StashSaveRequest {
            message: None,
            include_untracked: false,
            keep_index: false,
            paths: Vec::new(),
        };
        git_engine::save_stash(&self.path_argument(), &request)
    }
}

#[cfg(target_os = "macos")]
fn filesystem_folds_case(root: &Path) -> bool {
    const LOWER: &str = "ngg-case-probe";
    const UPPER: &str = "NGG-CASE-PROBE";
    std::fs::write(root.join(LOWER), b"probe").expect("write case probe");
    let folds = std::fs::metadata(root.join(UPPER)).is_ok();
    std::fs::remove_file(root.join(LOWER)).expect("remove case probe");
    folds
}

#[cfg(target_os = "macos")]
fn filesystem_folds_unicode(root: &Path) -> bool {
    const NFC: &str = "Ngg-Unicode-Caf\u{e9}-Probe";
    const NFD: &str = "Ngg-Unicode-Cafe\u{301}-Probe";
    std::fs::write(root.join(NFC), b"probe").expect("write NFC probe");
    let folds = std::fs::metadata(root.join(NFD)).is_ok();
    std::fs::remove_file(root.join(NFC)).expect("remove NFC probe");
    folds
}

#[cfg(not(target_os = "macos"))]
#[test]
fn save_stash_refuses_when_ignorecase_folds_a_different_tracked_path_onto_a_missing_folder() {
    let fixture = Fixture::new();
    let root = fixture.path();
    write_file(root, "docs/guide.txt", "guide\n");
    write_file(root, "DOCS", "unrelated\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "root"]);
    git(root, &["config", "core.ignorecase", "true"]);

    std::fs::remove_dir_all(root.join("docs")).unwrap();
    write_file(root, "docs", "replaced\n");

    let error = fixture.save_stash().unwrap_err();
    assert!(
        matches!(
            &error,
            Error::StashMutationRefused {
                reason: StashMutationRefusal::UntrackedFilesReplaced { paths },
                ..
            } if *paths == ["docs".to_owned()]
        ),
        "{error:?}"
    );
    assert_eq!(std::fs::read_to_string(root.join("docs")).unwrap(), "replaced\n");
}

#[test]
fn save_stash_keeps_the_edit_of_a_file_stored_with_a_decomposed_name() {
    const STORED: &str = "U\u{308}bersicht.txt";
    let fixture = Fixture::new();
    let root = fixture.path();
    write_file(root, "other.txt", "base\n");
    write_file(root, STORED, "original\n");
    git(root, &["-c", "core.precomposeunicode=false", "add", "."]);
    git(root, &["commit", "-qm", "root"]);
    write_file(root, "other.txt", "edited\n");
    assert!(fixture.save_stash().is_ok());

    write_file(root, STORED, "edited\n");
    let saved = fixture.save_stash().is_ok();
    let on_disk = std::fs::read_to_string(root.join(STORED)).unwrap();
    let stashed = saved
        && git(root, &["-c", "core.quotepath=false", "stash", "show", "-p", "stash@{0}"])
            .contains("+edited");
    assert!(stashed || on_disk == "edited\n", "saved: {saved}, on disk: {on_disk}");
}

#[cfg(target_os = "macos")]
#[test]
fn save_stash_refuses_to_lose_edits_after_a_case_only_rename_on_a_folding_disk() {
    let fixture = Fixture::new();
    let root = fixture.path();
    if !filesystem_folds_case(root) {
        eprintln!("skipping: {root:?} does not fold case");
        return;
    }
    write_file(root, "README.md", "original\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "root"]);

    git(root, &["mv", "README.md", "readme.md"]);
    write_file(root, "readme.md", "edited\n");

    let error = fixture.save_stash().unwrap_err();
    assert!(
        matches!(
            &error,
            Error::StashMutationRefused {
                reason: StashMutationRefusal::RenamedFileChanged { paths },
                ..
            } if *paths == ["README.md".to_owned()]
        ),
        "{error:?}"
    );
    assert_eq!(std::fs::read_to_string(root.join("readme.md")).unwrap(), "edited\n");
}

#[cfg(target_os = "macos")]
#[test]
fn switch_with_changes_refuses_a_decomposed_name_alias_standing_at_an_added_path() {
    const NFC_NAME: &str = "Ngg-Caf\u{e9}.txt";
    const NFD_NAME: &str = "Ngg-Cafe\u{301}.txt";

    let fixture = Fixture::new();
    let root = fixture.path();
    if !filesystem_folds_unicode(root) {
        eprintln!("skipping: {root:?} does not fold Unicode normalization");
        return;
    }
    write_file(root, "tracked.txt", "base\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["checkout", "-qb", "target"]);
    write_file(root, NFC_NAME, "from target\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "target"]);
    git(root, &["checkout", "-q", "main"]);

    write_file(root, NFD_NAME, "untracked alias\n");

    let request = SwitchWithChangesRequest {
        target: "target".to_owned(),
        choice: SwitchChangesChoice::Unspecified,
        include_untracked: false,
        expected_head_oid: Some(git(root, &["rev-parse", "HEAD"])),
        expected_branch: Some("main".to_owned()),
    };
    let error = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(
        matches!(
            &error,
            Error::SwitchMutationRefused {
                reason: SwitchMutationRefusal::FilesInTheWay { untracked, .. },
                ..
            } if untracked.contains(&NFC_NAME.to_owned())
        ),
        "{error:?}"
    );
    assert_eq!(std::fs::read_to_string(root.join(NFD_NAME)).unwrap(), "untracked alias\n");
}

#[test]
fn switching_never_overwrites_an_untracked_file_that_differs_only_in_case() {
    let fixture = Fixture::new();
    let root = fixture.path();
    write_file(root, "tracked.txt", "base\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["checkout", "-qb", "target"]);
    write_file(root, "notes.txt", "from target\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "target"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["config", "core.ignorecase", "false"]);
    write_file(root, "Notes.txt", "mine\n");

    let request = SwitchWithChangesRequest {
        target: "target".to_owned(),
        choice: SwitchChangesChoice::Unspecified,
        include_untracked: false,
        expected_head_oid: Some(git(root, &["rev-parse", "HEAD"])),
        expected_branch: Some("main".to_owned()),
    };
    let switched = git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    assert_eq!(std::fs::read_to_string(root.join("Notes.txt")).unwrap(), "mine\n", "{switched:?}");
}

#[test]
fn a_fast_forward_never_overwrites_an_untracked_file_that_differs_only_in_case() {
    let fixture = Fixture::new();
    let root = fixture.path();
    write_file(root, "tracked.txt", "base\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["checkout", "-qb", "target"]);
    write_file(root, "notes.txt", "from target\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "target"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["config", "core.ignorecase", "false"]);
    write_file(root, "Notes.txt", "mine\n");

    let merged = git_engine::start_fast_forward_merge(
        &fixture.path_argument(),
        "target",
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );

    assert_eq!(std::fs::read_to_string(root.join("Notes.txt")).unwrap(), "mine\n", "{merged:?}");
}

#[test]
fn switching_over_a_rename_that_changes_only_the_case_is_not_refused() {
    let fixture = Fixture::new();
    let root = fixture.path();
    write_file(root, "README.md", "same\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["checkout", "-qb", "target"]);
    git(root, &["mv", "README.md", "readme.md"]);
    git(root, &["commit", "-qm", "target"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["config", "core.ignorecase", "false"]);

    let request = SwitchWithChangesRequest {
        target: "target".to_owned(),
        choice: SwitchChangesChoice::Unspecified,
        include_untracked: false,
        expected_head_oid: Some(git(root, &["rev-parse", "HEAD"])),
        expected_branch: Some("main".to_owned()),
    };
    git_engine::switch_with_changes(
        &fixture.path_argument(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("switch");

    let names: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_ascii_lowercase() == "readme.md")
        .collect();
    assert_eq!(names, ["readme.md"]);
    assert_eq!(std::fs::read_to_string(root.join("readme.md")).unwrap(), "same\n");
}

#[test]
fn popping_a_stash_never_overwrites_an_untracked_file_that_differs_only_in_case() {
    let fixture = Fixture::new();
    let root = fixture.path();
    write_file(root, "tracked.txt", "base\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["config", "core.ignorecase", "false"]);
    write_file(root, "notes.txt", "stashed\n");
    git(root, &["stash", "push", "-q", "--include-untracked"]);
    write_file(root, "Notes.txt", "mine\n");

    let request = shared_types::StashPopRequest {
        index: 0,
        oid: git(root, &["rev-parse", "stash@{0}"]),
        reinstate_index: false,
    };
    let popped = git_engine::pop_stash(
        &fixture.path_argument(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    assert_eq!(std::fs::read_to_string(root.join("Notes.txt")).unwrap(), "mine\n", "{popped:?}");
}

#[test]
fn a_rebase_never_overwrites_an_untracked_file_that_differs_only_in_case() {
    for (added, mine) in [("notes.txt", "Notes.txt"), ("\u{e4}rger.txt", "\u{c4}rger.txt")] {
        let fixture = Fixture::new();
        let root = fixture.path();
        write_file(root, "tracked.txt", "base\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        git(root, &["checkout", "-qb", "upstream"]);
        write_file(root, added, "from upstream\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "upstream"]);
        git(root, &["checkout", "-q", "main"]);
        write_file(root, "local.txt", "local\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "local"]);
        git(root, &["config", "core.ignorecase", "false"]);
        write_file(root, mine, "mine\n");

        let path = fixture.path_argument();
        let upstream = git(root, &["rev-parse", "upstream"]);
        let head = git(root, &["rev-parse", "HEAD"]);
        let plan = git_engine::build_rebase_plan(&path, &upstream, &head).expect("rebase plan");
        let rebased = git_engine::execute_rebase_plan(
            &path,
            plan,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        );

        assert_eq!(
            std::fs::read_to_string(root.join(mine)).unwrap(),
            "mine\n",
            "{mine}: {rebased:?}"
        );
    }
}

#[test]
fn an_abort_succeeds_over_a_conflicted_file_with_a_non_ascii_name() {
    const NAME: &str = "gr\u{fc}n.txt";
    for rebasing in [false, true] {
        let fixture = Fixture::new();
        let root = fixture.path();
        write_file(root, NAME, "base\n");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        git(root, &["checkout", "-qb", "topic"]);
        write_file(root, NAME, "topic\n");
        git(root, &["commit", "-qam", "topic"]);
        git(root, &["checkout", "-q", "main"]);
        write_file(root, NAME, "main\n");
        git(root, &["commit", "-qam", "main"]);
        let path = fixture.path_argument();
        let topic = git(root, &["rev-parse", "topic"]);
        let head = git(root, &["rev-parse", "HEAD"]);
        let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
        let policy = git_engine::StructuralPolicy::Disabled;

        let stopped = if rebasing {
            format!(
                "{:?}",
                git_engine::run_native_rebase(&path, &topic, &head, environment, policy)
            )
        } else {
            format!(
                "{:?}",
                git_engine::start_merge(&path, "topic", false, None, environment, policy)
            )
        };
        assert!(
            !git_engine::get_merge_conflicts(&path).expect("conflicts").is_empty(),
            "{stopped}"
        );

        let aborted = if rebasing {
            git_engine::abort_native_rebase(&path, environment).map(drop)
        } else {
            git_engine::abort_merge(&path, environment).map(drop)
        };

        aborted.expect("abort");
        assert_eq!(std::fs::read_to_string(root.join(NAME)).unwrap(), "main\n");
    }
}
