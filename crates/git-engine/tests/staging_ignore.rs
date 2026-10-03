use crate::common;

use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};

use common::scratch_repo_path;
use git2::Repository;

const EXPECTED_ESCAPE_CASES: usize = 4;
const EXPECTED_DEDUP_CALLS: usize = 3;
const EXPECTED_DEDUP_LINES: usize = 1;
const EXPECTED_APPENDED_LINES: usize = 2;
const SEEDED_PATTERNS: [&str; 2] = ["/notes.md", "/keep.txt"];
const GITIGNORE: &str = ".gitignore";
const DOCUMENT_DIRECTORY: &str = "docs";
const RAW_BRACKET_PATH: &str = "a[1].txt";
const ESCAPED_BRACKET_PATTERN: &str = "/a\\[1\\].txt";
const NON_UTF8_PATH: &[u8] = b"untracked-\xff.txt";
const NON_UTF8_PATTERN: &[u8] = b"/untracked-\xff.txt\n";
const NON_UTF8_LINE_BREAK_PATHS: [&[u8]; 2] =
    [b"untracked-\xff\nvictim", b"untracked-\xff\rvictim"];
const LINE_BREAK_COMPANION: &str = "victim";
const EXPECTED_LINE_BREAK_STATUS_ENTRIES: usize = 3;
const CONCURRENT_IGNORE_REQUESTS: usize = 24;
const CONCURRENT_IGNORE_ROUNDS: usize = 2;
const EXPECTED_GITIGNORE_LIMIT_BYTES: usize = 1024 * 1024;

struct Case {
    target: &'static str,
    pattern: &'static str,
    companion: &'static str,
}

const CASES: [Case; EXPECTED_ESCAPE_CASES] = [
    Case { target: "#notes.md", pattern: "/\\#notes.md", companion: "notes.md" },
    Case { target: "!keep.txt", pattern: "/\\!keep.txt", companion: "keep.txt" },
    Case { target: RAW_BRACKET_PATH, pattern: ESCAPED_BRACKET_PATTERN, companion: "a1.txt" },
    Case { target: "README.md", pattern: "/README.md", companion: "docs/README.md" },
];

struct Scratch {
    path: PathBuf,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch(name: &str) -> Scratch {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    Repository::init(&path).expect("repository must be initializable");
    let canonical = path.canonicalize().expect("scratch path must be canonicalizable");
    Scratch { path: canonical }
}

fn repo_argument(scratch: &Scratch) -> &str {
    scratch.path.to_str().expect("scratch path must be valid utf8")
}

fn gitignore_lines(scratch: &Scratch) -> Vec<String> {
    std::fs::read_to_string(scratch.path.join(GITIGNORE))
        .expect("gitignore must be readable")
        .lines()
        .map(str::to_string)
        .collect()
}

fn ignored(scratch: &Scratch, path: &str) -> bool {
    Repository::open(&scratch.path)
        .expect("repository must be reopenable")
        .is_path_ignored(Path::new(path))
        .expect("ignore rules must be evaluable")
}

#[test]
fn ignore_file_refuses_symlink_without_touching_external_target() {
    let scratch = scratch("ignore-symlink");
    let external = tempfile::tempdir().unwrap();
    let outside = external.path().join("ignore-target");
    std::fs::write(&outside, b"external\n").unwrap();
    symlink(&outside, scratch.path.join(GITIGNORE)).unwrap();
    std::fs::write(scratch.path.join(RAW_BRACKET_PATH), b"content").unwrap();

    let result = git_engine::ignore_file(repo_argument(&scratch), RAW_BRACKET_PATH);
    assert!(matches!(result, Err(shared_errors::Error::Validation { .. })));
    assert_eq!(std::fs::read(&outside).unwrap(), b"external\n");
    assert!(std::fs::symlink_metadata(scratch.path.join(GITIGNORE)).unwrap().is_symlink());
}

#[test]
fn ignore_file_replaces_the_inode_when_adding_a_rule() {
    let scratch = scratch("ignore-publication");
    let ignore_path = scratch.path.join(GITIGNORE);
    std::fs::write(&ignore_path, b"existing\n").unwrap();
    std::fs::write(scratch.path.join(RAW_BRACKET_PATH), b"content").unwrap();
    let before = std::fs::metadata(&ignore_path).unwrap().ino();

    git_engine::ignore_file(repo_argument(&scratch), RAW_BRACKET_PATH).unwrap();

    assert_ne!(std::fs::metadata(&ignore_path).unwrap().ino(), before);
    assert_eq!(std::fs::read(ignore_path).unwrap(), b"existing\n/a\\[1\\].txt\n");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn ignore_file_preserves_owner_group_mode_and_extended_attributes() {
    let scratch = scratch("ignore-metadata");
    let ignore_path = scratch.path.join(GITIGNORE);
    std::fs::write(&ignore_path, b"existing\n").expect("seed ignore file");
    std::fs::set_permissions(&ignore_path, std::fs::Permissions::from_mode(0o664))
        .expect("set collaborative permissions");
    let before = std::fs::metadata(&ignore_path).expect("original metadata");
    let name = std::ffi::CString::new(if cfg!(target_os = "macos") {
        "com.gitvane.test"
    } else {
        "user.gitvane_test"
    })
    .expect("attribute name");
    let value = b"metadata retained";
    let original = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&ignore_path)
        .expect("open original");
    #[cfg(target_os = "macos")]
    let set = unsafe {
        libc::fsetxattr(
            original.as_raw_fd(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    #[cfg(target_os = "linux")]
    let set = unsafe {
        libc::fsetxattr(original.as_raw_fd(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0)
    };
    assert_eq!(set, 0, "set attribute: {}", std::io::Error::last_os_error());
    std::fs::write(scratch.path.join(RAW_BRACKET_PATH), b"content").expect("target file");

    git_engine::ignore_file(repo_argument(&scratch), RAW_BRACKET_PATH).expect("add ignore rule");

    let after = std::fs::metadata(&ignore_path).expect("replacement metadata");
    assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
    assert_eq!(after.mode() & 0o777, before.mode() & 0o777);
    let replacement = std::fs::File::open(ignore_path).expect("open replacement");
    let mut copied = [0_u8; 64];
    #[cfg(target_os = "macos")]
    let length = unsafe {
        libc::fgetxattr(
            replacement.as_raw_fd(),
            name.as_ptr(),
            copied.as_mut_ptr().cast(),
            copied.len(),
            0,
            0,
        )
    };
    #[cfg(target_os = "linux")]
    let length = unsafe {
        libc::fgetxattr(
            replacement.as_raw_fd(),
            name.as_ptr(),
            copied.as_mut_ptr().cast(),
            copied.len(),
        )
    };
    assert_eq!(length, value.len() as isize);
    assert_eq!(&copied[..value.len()], value);
}

#[test]
fn ignore_file_refuses_read_only_gitignore_without_replacing_it() {
    let scratch = scratch("ignore-read-only");
    let ignore_path = scratch.path.join(GITIGNORE);
    std::fs::write(&ignore_path, b"existing\n").expect("seed ignore file");
    std::fs::set_permissions(&ignore_path, std::fs::Permissions::from_mode(0o444))
        .expect("make ignore file read only");
    let original_inode = std::fs::metadata(&ignore_path).expect("ignore metadata").ino();

    let result = git_engine::ignore_file(repo_argument(&scratch), RAW_BRACKET_PATH);

    assert!(matches!(result, Err(shared_errors::Error::Repo { operation: "write_gitignore", .. })));
    assert_eq!(std::fs::read(&ignore_path).expect("ignore file"), b"existing\n");
    assert_eq!(std::fs::metadata(&ignore_path).expect("ignore metadata").ino(), original_inode);
}

#[test]
fn ignore_file_rejects_gitignore_over_the_size_limit_without_replacing_it() {
    let scratch = scratch("ignore-oversized");
    let ignore_path = scratch.path.join(GITIGNORE);
    let original = vec![b'x'; EXPECTED_GITIGNORE_LIMIT_BYTES + 1];
    std::fs::write(&ignore_path, &original).expect("seed oversized gitignore");
    std::fs::write(scratch.path.join(RAW_BRACKET_PATH), b"content")
        .expect("target file must be writable");

    let result = git_engine::ignore_file(repo_argument(&scratch), RAW_BRACKET_PATH);

    assert!(matches!(
        result,
        Err(shared_errors::Error::OutputLimitExceeded {
            operation: "read_gitignore",
            limit: EXPECTED_GITIGNORE_LIMIT_BYTES,
        })
    ));
    assert_eq!(std::fs::read(&ignore_path).expect("gitignore remains readable"), original);
}

#[test]
fn ignore_file_writes_anchored_escaped_patterns() {
    let scratch = scratch("ignore-escape");
    std::fs::create_dir_all(scratch.path.join(DOCUMENT_DIRECTORY))
        .expect("document directory must be creatable");
    let seeded = SEEDED_PATTERNS.map(|pattern| format!("{pattern}\n")).concat();
    std::fs::write(scratch.path.join(GITIGNORE), seeded).expect("seed must be writable");
    for case in &CASES {
        std::fs::write(scratch.path.join(case.target), case.target)
            .expect("target file must be writable");
    }
    std::fs::write(scratch.path.join(CASES[2].companion), CASES[2].companion)
        .expect("companion file must be writable");
    std::fs::write(scratch.path.join(CASES[3].companion), CASES[3].companion)
        .expect("companion file must be writable");

    let mut checked = 0usize;
    for case in &CASES {
        let companion_before = ignored(&scratch, case.companion);
        git_engine::ignore_file(repo_argument(&scratch), case.target)
            .expect("ignore_file must succeed");
        assert!(ignored(&scratch, case.target), "{} must be ignored", case.target);
        assert_eq!(
            ignored(&scratch, case.companion),
            companion_before,
            "{} must keep its ignore state",
            case.companion
        );
        checked += 1;
    }

    assert_eq!(checked, EXPECTED_ESCAPE_CASES);
    let lines = gitignore_lines(&scratch);
    assert_eq!(lines.len(), SEEDED_PATTERNS.len() + checked);
    let written = CASES.iter().filter(|case| lines.iter().any(|line| line == case.pattern)).count();
    assert_eq!(written, checked);
}

#[test]
fn ignore_file_appends_each_pattern_once() {
    let scratch = scratch("ignore-dedup");
    std::fs::write(scratch.path.join(RAW_BRACKET_PATH), RAW_BRACKET_PATH)
        .expect("target file must be writable");

    let mut calls = 0usize;
    for _ in 0..EXPECTED_DEDUP_CALLS {
        git_engine::ignore_file(repo_argument(&scratch), RAW_BRACKET_PATH)
            .expect("ignore_file must succeed");
        calls += 1;
    }

    assert_eq!(calls, EXPECTED_DEDUP_CALLS);
    let lines = gitignore_lines(&scratch);
    assert_eq!(lines.len(), EXPECTED_DEDUP_LINES);
    let matching = lines.iter().filter(|line| *line == ESCAPED_BRACKET_PATTERN).count();
    assert_eq!(matching, EXPECTED_DEDUP_LINES);
    assert!(ignored(&scratch, RAW_BRACKET_PATH));
}

#[test]
fn ignore_file_does_not_treat_an_unescaped_line_as_the_pattern() {
    let scratch = scratch("ignore-desync");
    std::fs::write(scratch.path.join(RAW_BRACKET_PATH), RAW_BRACKET_PATH)
        .expect("target file must be writable");
    std::fs::write(scratch.path.join(GITIGNORE), format!("{RAW_BRACKET_PATH}\n"))
        .expect("seed must be writable");
    assert!(!ignored(&scratch, RAW_BRACKET_PATH));

    git_engine::ignore_file(repo_argument(&scratch), RAW_BRACKET_PATH)
        .expect("ignore_file must succeed");

    let lines = gitignore_lines(&scratch);
    assert_eq!(lines.len(), EXPECTED_APPENDED_LINES);
    assert_eq!(lines[EXPECTED_APPENDED_LINES - 1], ESCAPED_BRACKET_PATTERN);
    assert!(ignored(&scratch, RAW_BRACKET_PATH));
}

#[test]
fn ignore_file_separates_a_file_without_a_trailing_newline() {
    let scratch = scratch("ignore-newline");
    std::fs::write(scratch.path.join(GITIGNORE), SEEDED_PATTERNS[0])
        .expect("seed must be writable");
    std::fs::write(scratch.path.join(RAW_BRACKET_PATH), RAW_BRACKET_PATH)
        .expect("target file must be writable");

    git_engine::ignore_file(repo_argument(&scratch), RAW_BRACKET_PATH)
        .expect("ignore_file must succeed");

    let lines = gitignore_lines(&scratch);
    assert_eq!(lines.len(), EXPECTED_APPENDED_LINES);
    assert_eq!(lines[0], SEEDED_PATTERNS[0]);
    assert_eq!(lines[EXPECTED_APPENDED_LINES - 1], ESCAPED_BRACKET_PATTERN);
}

#[test]
fn ignore_file_uses_listed_non_utf8_path_bytes() {
    let scratch = scratch("ignore-non-utf8");
    let relative = Path::new(std::ffi::OsStr::from_bytes(NON_UTF8_PATH));
    std::fs::write(scratch.path.join(relative), b"content").unwrap();
    let status = git_engine::get_repository_status(repo_argument(&scratch)).unwrap();
    assert_eq!(status.entries.len(), 1);
    let identity = &status.entries[0].path;
    assert!(identity.starts_with("git-raw-path:"));

    git_engine::ignore_file(repo_argument(&scratch), identity).unwrap();

    assert_eq!(std::fs::read(scratch.path.join(GITIGNORE)).unwrap(), NON_UTF8_PATTERN);
    assert!(Repository::open(&scratch.path).unwrap().is_path_ignored(relative).unwrap());
    git_engine::ignore_file(repo_argument(&scratch), identity).unwrap();
    assert_eq!(std::fs::read(scratch.path.join(GITIGNORE)).unwrap(), NON_UTF8_PATTERN);
}

#[test]
fn ignore_file_rejects_listed_line_break_paths_without_changing_rules() {
    for (index, raw_path) in NON_UTF8_LINE_BREAK_PATHS.iter().enumerate() {
        let scratch = scratch(&format!("ignore-line-break-{index}"));
        let relative = Path::new(std::ffi::OsStr::from_bytes(raw_path));
        let gitignore = scratch.path.join(GITIGNORE);
        let original_rules = format!("{}\n", SEEDED_PATTERNS[0]);
        std::fs::write(&gitignore, original_rules.as_bytes()).unwrap();
        std::fs::write(scratch.path.join(relative), b"target").unwrap();
        std::fs::write(scratch.path.join(LINE_BREAK_COMPANION), b"companion").unwrap();

        let status = git_engine::get_repository_status(repo_argument(&scratch)).unwrap();
        assert_eq!(status.entries.len(), EXPECTED_LINE_BREAK_STATUS_ENTRIES);
        let identities: Vec<_> =
            status.entries.iter().filter(|entry| entry.path.starts_with("git-raw-path:")).collect();
        assert_eq!(identities.len(), 1);
        let result = git_engine::ignore_file(repo_argument(&scratch), &identities[0].path);

        assert!(matches!(result, Err(shared_errors::Error::Validation { .. })));
        assert_eq!(std::fs::read(&gitignore).unwrap(), original_rules.as_bytes());
        let repo = Repository::open(&scratch.path).unwrap();
        assert!(!repo.is_path_ignored(relative).unwrap());
        assert!(!repo.is_path_ignored(Path::new(LINE_BREAK_COMPANION)).unwrap());
    }
}

#[test]
fn concurrent_ignore_requests_preserve_every_pattern() {
    let scratch = scratch("ignore-concurrent");
    let expected = CONCURRENT_IGNORE_REQUESTS * CONCURRENT_IGNORE_ROUNDS;
    let mut requested = Vec::with_capacity(expected);
    for round in 0..CONCURRENT_IGNORE_ROUNDS {
        let barrier = Arc::new(Barrier::new(CONCURRENT_IGNORE_REQUESTS));
        let mut workers = Vec::with_capacity(CONCURRENT_IGNORE_REQUESTS);
        for index in 0..CONCURRENT_IGNORE_REQUESTS {
            let path = format!("concurrent-{round}-{index}.txt");
            std::fs::write(scratch.path.join(&path), b"content").expect("create target");
            requested.push(format!("/{path}"));
            let root = scratch.path.clone();
            let start = Arc::clone(&barrier);
            workers.push(std::thread::spawn(move || {
                start.wait();
                git_engine::ignore_file(root.to_str().expect("repository path"), &path)
            }));
        }
        for worker in workers {
            worker.join().expect("ignore worker").expect("ignore request");
        }
    }

    let lines = gitignore_lines(&scratch);
    assert!(requested.len() >= CONCURRENT_IGNORE_REQUESTS);
    assert!(lines.len() >= CONCURRENT_IGNORE_REQUESTS);
    assert_eq!(lines.len(), expected);
    for pattern in requested {
        assert_eq!(lines.iter().filter(|line| *line == &pattern).count(), 1);
    }
}
