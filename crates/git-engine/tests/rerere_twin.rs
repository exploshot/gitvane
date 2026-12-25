use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use git_engine::{GitEnvironmentPolicy, create_commit, rerere};
use git2::Repository;
use shared_types::{CommitRequest, Signature};

use crate::common::git_twin::{
    AUTHOR_EMAIL, AUTHOR_NAME, FIXED_AUTHOR_DATE, FIXED_COMMITTER_DATE, TwinRepos, real_git,
    real_git_output,
};

const FILE: &str = "tracked.txt";
const RESOLUTION: &str = "lead\nresolved\ntrail\n";
const POLICY: GitEnvironmentPolicy = GitEnvironmentPolicy::ScrubInherited;

fn twins(name: &str) -> TwinRepos {
    let twin = TwinRepos::init(name);
    for path in [&twin.gitvane_path, &twin.git_path] {
        let repo = Repository::open(path).unwrap();
        repo.set_head("refs/heads/main").unwrap();
        let mut config = repo.config().unwrap();
        config.set_i64("gc.auto", 0).unwrap();
        fs::write(path.join(FILE), "lead\nbase\ntrail\n").unwrap();
        real_git(path, &["add", FILE]);
        real_git(path, &["commit", "-qm", "base"]);
        real_git(path, &["checkout", "-qb", "topic"]);
        fs::write(path.join(FILE), "lead\nz-theirs\ntrail\n").unwrap();
        real_git(path, &["commit", "-qam", "theirs"]);
        real_git(path, &["checkout", "-q", "main"]);
        fs::write(path.join(FILE), "lead\na-ours\ntrail\n").unwrap();
        real_git(path, &["commit", "-qam", "ours"]);
        config.set_bool("rerere.enabled", true).unwrap();
        config.set_bool("rerere.autoUpdate", false).unwrap();
        assert!(cache(&repo).is_empty(), "rerere cache must start empty");
        assert!(tracking(&repo).is_none(), "rerere tracking must start absent");
    }
    twin
}

fn conflict(path: &Path) {
    let output =
        real_git_output(path, &["-c", "rerere.enabled=false", "merge", "--no-commit", "topic"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let repo = Repository::open(path).unwrap();
    assert!(repo.index().unwrap().has_conflicts());
}

fn ours(path: &Path) {
    let repo = Repository::open(path).unwrap();
    assert!(!repo.index().unwrap().is_empty());
    let messages = rerere::run(&repo, POLICY).unwrap();
    assert!(!messages.iter().any(|message| message.starts_with("warning:")), "{messages:?}");
}

fn record(path: &Path, gitvane: bool) {
    let repo = Repository::open(path).unwrap();
    fs::write(path.join(FILE), RESOLUTION).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    index.write().unwrap();
    if gitvane {
        create_commit(
            path.to_str().unwrap(),
            &CommitRequest {
                message: "resolved".to_owned(),
                author: Signature {
                    name: AUTHOR_NAME.to_owned(),
                    email: AUTHOR_EMAIL.to_owned(),
                    timestamp: git2::Time::parse_seconds(FIXED_AUTHOR_DATE).unwrap(),
                    offset_minutes: 0,
                },
                author_date: Some(FIXED_AUTHOR_DATE.to_owned()),
                committer_date: Some(FIXED_COMMITTER_DATE.to_owned()),
                no_verify: true,
            },
            POLICY,
        )
        .unwrap();
    } else {
        real_git(path, &["commit", "--no-verify", "-qm", "resolved"]);
    }
}

fn files(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, directory: &Path, output: &mut BTreeMap<PathBuf, Vec<u8>>) {
        if !directory.exists() {
            return;
        }
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(root, &path, output);
            } else {
                output.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut output = BTreeMap::new();
    walk(directory, directory, &mut output);
    output
}

fn cache(repo: &Repository) -> BTreeMap<PathBuf, Vec<u8>> {
    files(&repo.commondir().join("rr-cache"))
}

fn tracking(repo: &Repository) -> Option<Vec<u8>> {
    match fs::read(repo.path().join("MERGE_RR")) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("{error}"),
    }
}

fn assert_same(twin: &TwinRepos) {
    assert_eq!(cache(&twin.gitvane), cache(&twin.git), "cache bytes or variant names differ");
    assert_eq!(tracking(&twin.gitvane), tracking(&twin.git), "MERGE_RR differs");
    assert_eq!(
        fs::read(twin.gitvane_path.join(FILE)).unwrap(),
        fs::read(twin.git_path.join(FILE)).unwrap(),
        "working contents differ"
    );
    assert_eq!(
        real_git(&twin.gitvane_path, &["ls-files", "--stage"]),
        real_git(&twin.git_path, &["ls-files", "--stage"]),
        "index stages differ"
    );
}

fn copy_cache(from: &Repository, to: &Repository) {
    let source = cache(from);
    assert!(!source.is_empty(), "cache transfer must have a population");
    for (relative, bytes) in source {
        let target = to.commondir().join("rr-cache").join(relative);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, bytes).unwrap();
    }
}

#[test]
fn records_and_replays_both_directions_with_and_without_staging() {
    for gitvane_records in [false, true] {
        for auto_update in [false, true] {
            let twin = twins("rerere-both-directions");
            let source = if gitvane_records { &twin.gitvane_path } else { &twin.git_path };
            conflict(source);
            if gitvane_records {
                ours(source);
            } else {
                real_git(source, &["rerere"]);
            }
            let repo = Repository::open(source).unwrap();
            let before = cache(&repo);
            assert!(!before.is_empty());
            let preimages =
                before.keys().filter(|path| path.file_name().unwrap() == "preimage").count();
            assert_eq!(preimages, repo.index().unwrap().conflicts().unwrap().count());
            record(source, gitvane_records);
            assert!(cache(&repo).keys().any(|path| path.file_name().unwrap() == "postimage"));
            if gitvane_records {
                copy_cache(&twin.gitvane, &twin.git);
            } else {
                copy_cache(&twin.git, &twin.gitvane);
            }
            real_git(source, &["reset", "--hard", "HEAD^"]);
            for path in [&twin.gitvane_path, &twin.git_path] {
                Repository::open(path)
                    .unwrap()
                    .config()
                    .unwrap()
                    .set_bool("rerere.autoUpdate", auto_update)
                    .unwrap();
                conflict(path);
            }
            ours(&twin.gitvane_path);
            real_git(&twin.git_path, &["rerere"]);
            assert_eq!(fs::read_to_string(twin.gitvane_path.join(FILE)).unwrap(), RESOLUTION);
            assert_eq!(twin.gitvane.index().unwrap().has_conflicts(), !auto_update);
            assert_same(&twin);
        }
    }
}

#[test]
fn conflict_styles_marker_sizes_and_nested_hunks_match_git() {
    for style in ["merge", "diff3", "zdiff3"] {
        for size in [7, 11] {
            let twin = twins("rerere-normalization");
            for path in [&twin.gitvane_path, &twin.git_path] {
                real_git(path, &["config", "merge.conflictStyle", style]);
                fs::write(
                    path.join(".gitattributes"),
                    format!("{FILE} conflict-marker-size={size}\n"),
                )
                .unwrap();
                conflict(path);
            }
            ours(&twin.gitvane_path);
            real_git(&twin.git_path, &["rerere"]);
            assert!(!cache(&twin.git).is_empty());
            assert_same(&twin);
        }
    }
    let inputs = [
        "prefix\n<<<<<<< ours\nz\n<<<<<<< inner ours\nb\n=======\na\n>>>>>>> inner theirs\n=======\ny\n>>>>>>> theirs\nsuffix\n",
        "<<<<<<< ours\nb\n||||||| base\ndiscarded base\n=======\na\n>>>>>>> theirs\n",
        "<<<<<<< ours\nb\n=======\na\n>>>>>>> theirs\ncontext\n<<<<<<< ours\nd\n=======\nc\n>>>>>>> theirs\n",
        "<<<<<<< ours\nb\n=======\na\n>>>>>>> theirs\nlast without newline",
        "<<<<<<< ours\nb\n||||||| base\n<<<<<<< base ours\nz\n=======\ny\n>>>>>>> base theirs\n=======\na\n>>>>>>> theirs\n",
    ];
    for input in inputs {
        let twin = twins("rerere-nested");
        for path in [&twin.gitvane_path, &twin.git_path] {
            conflict(path);
            fs::write(path.join(FILE), input).unwrap();
        }
        ours(&twin.gitvane_path);
        real_git(&twin.git_path, &["rerere"]);
        assert!(!cache(&twin.git).is_empty());
        assert_same(&twin);
    }
}

#[test]
fn enabled_defaults_to_common_cache_and_explicit_disable_wins() {
    for existing in [false, true] {
        let twin = twins("rerere-enabled");
        for path in [&twin.gitvane_path, &twin.git_path] {
            let repo = Repository::open(path).unwrap();
            repo.config().unwrap().remove("rerere.enabled").unwrap();
            if existing {
                fs::create_dir(repo.commondir().join("rr-cache")).unwrap();
            }
            conflict(path);
        }
        ours(&twin.gitvane_path);
        real_git(&twin.git_path, &["rerere"]);
        assert_eq!(!cache(&twin.git).is_empty(), existing);
        assert_same(&twin);
        for path in [&twin.gitvane_path, &twin.git_path] {
            Repository::open(path)
                .unwrap()
                .config()
                .unwrap()
                .set_bool("rerere.enabled", false)
                .unwrap();
        }
        let before = cache(&twin.gitvane);
        let before_tracking = tracking(&twin.gitvane);
        ours(&twin.gitvane_path);
        real_git(&twin.git_path, &["rerere"]);
        assert_eq!(cache(&twin.gitvane), before);
        assert_eq!(tracking(&twin.gitvane), before_tracking);
        assert_same(&twin);
    }
}

#[test]
fn clear_removes_only_unresolved_variants_like_git() {
    let twin = twins("rerere-clear");
    for path in [&twin.gitvane_path, &twin.git_path] {
        conflict(path);
    }
    ours(&twin.gitvane_path);
    real_git(&twin.git_path, &["rerere"]);
    let originals = cache(&twin.git);
    assert!(!originals.is_empty());
    for repo in [&twin.gitvane, &twin.git] {
        for (relative, bytes) in &originals {
            let directory = repo.commondir().join("rr-cache").join(relative.parent().unwrap());
            fs::write(directory.join("preimage.1"), bytes).unwrap();
            fs::write(directory.join("postimage.1"), RESOLUTION).unwrap();
            let id = relative.parent().unwrap().to_str().unwrap();
            let mut rr = tracking(repo).unwrap();
            rr.extend_from_slice(format!("{id}.1\tresolved.txt\0").as_bytes());
            fs::write(repo.path().join("MERGE_RR"), rr).unwrap();
        }
    }
    rerere::clear(&twin.gitvane).unwrap();
    real_git(&twin.git_path, &["rerere", "clear"]);
    assert_same(&twin);
    assert_eq!(cache(&twin.gitvane).len(), originals.len() * 2);
    assert!(tracking(&twin.gitvane).is_none());
}

#[test]
fn corrupt_cache_is_preserved_and_does_not_replace_the_conflict() {
    let twin = twins("rerere-corrupt");
    conflict(&twin.gitvane_path);
    ours(&twin.gitvane_path);
    let before = cache(&twin.gitvane);
    assert!(!before.is_empty());
    let directory = before.keys().next().unwrap().parent().unwrap();
    let preimage = twin.gitvane.commondir().join("rr-cache").join(directory).join("preimage");
    fs::write(&preimage, "damaged preimage\n").unwrap();
    fs::write(preimage.with_file_name("postimage"), "wrong resolution\n").unwrap();
    let original = fs::read(twin.gitvane_path.join(FILE)).unwrap();
    fs::remove_file(twin.gitvane.path().join("MERGE_RR")).unwrap();
    ours(&twin.gitvane_path);
    assert_eq!(fs::read(twin.gitvane_path.join(FILE)).unwrap(), original);
    assert_eq!(fs::read_to_string(&preimage).unwrap(), "damaged preimage\n");
    assert!(twin.gitvane.index().unwrap().has_conflicts());
}

#[test]
fn cache_links_and_tracking_path_traversal_are_rejected_without_writes() {
    use std::os::unix::fs::symlink;
    let twin = twins("rerere-unsafe");
    conflict(&twin.gitvane_path);
    ours(&twin.gitvane_path);
    let rr = tracking(&twin.gitvane).unwrap();
    assert!(!rr.is_empty());
    let tab = rr.iter().position(|byte| *byte == b'\t').unwrap();
    let mut injected = rr[..=tab].to_vec();
    injected.extend_from_slice(b"../outside\0");
    fs::write(twin.gitvane.path().join("MERGE_RR"), &injected).unwrap();
    assert!(rerere::run(&twin.gitvane, POLICY).is_err());
    assert_eq!(tracking(&twin.gitvane).unwrap(), injected);
    let cache_before = cache(&twin.gitvane);
    let relative = cache_before.keys().next().unwrap();
    let preimage = twin.gitvane.commondir().join("rr-cache").join(relative);
    let sentinel = twin.gitvane_path.join("sentinel");
    fs::write(&sentinel, "keep me").unwrap();
    fs::remove_file(&preimage).unwrap();
    symlink(&sentinel, &preimage).unwrap();
    fs::write(preimage.with_file_name("postimage"), "wrong\n").unwrap();
    fs::remove_file(twin.gitvane.path().join("MERGE_RR")).unwrap();
    ours(&twin.gitvane_path);
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "keep me");
    assert!(twin.gitvane.index().unwrap().has_conflicts());
}

#[test]
fn numbered_variants_written_by_either_implementation_replay() {
    for gitvane_records in [false, true] {
        let twin = twins("rerere-numbered");
        let source = if gitvane_records { &twin.gitvane_path } else { &twin.git_path };
        conflict(source);
        if gitvane_records {
            ours(source);
        } else {
            real_git(source, &["rerere"]);
        }
        record(source, gitvane_records);
        let source_repo = Repository::open(source).unwrap();
        let population = cache(&source_repo);
        assert!(!population.is_empty());
        for relative in population.keys() {
            let original = source_repo.commondir().join("rr-cache").join(relative);
            let name = original.file_name().unwrap().to_str().unwrap();
            fs::rename(&original, original.with_file_name(format!("{name}.1"))).unwrap();
        }
        if gitvane_records {
            copy_cache(&twin.gitvane, &twin.git);
        } else {
            copy_cache(&twin.git, &twin.gitvane);
        }
        real_git(source, &["reset", "--hard", "HEAD^"]);
        for path in [&twin.gitvane_path, &twin.git_path] {
            conflict(path);
        }
        ours(&twin.gitvane_path);
        real_git(&twin.git_path, &["rerere"]);
        assert_eq!(fs::read_to_string(twin.gitvane_path.join(FILE)).unwrap(), RESOLUTION);
        assert!(cache(&twin.git).keys().any(|path| path.file_name().unwrap() == "thisimage.1"));
        assert_same(&twin);
    }
}

#[test]
fn replay_must_resolve_every_hunk_and_failed_replay_creates_a_variant() {
    let twin = twins("rerere-incomplete");
    for path in [&twin.gitvane_path, &twin.git_path] {
        conflict(path);
    }
    ours(&twin.gitvane_path);
    real_git(&twin.git_path, &["rerere"]);
    let conflict_bytes = fs::read(twin.gitvane_path.join(FILE)).unwrap();
    let original_cache = cache(&twin.gitvane);
    assert!(!original_cache.is_empty());
    for repo in [&twin.gitvane, &twin.git] {
        let dir = original_cache.keys().next().unwrap().parent().unwrap();
        let directory = repo.commondir().join("rr-cache").join(dir);
        fs::write(directory.join("postimage"), "changed lead\nresolved\ntrail\n").unwrap();
        fs::remove_file(repo.path().join("MERGE_RR")).unwrap();
        let current = String::from_utf8(conflict_bytes.clone()).unwrap().replacen(
            "lead\n",
            "other lead\n",
            1,
        );
        fs::write(repo.workdir().unwrap().join(FILE), current).unwrap();
    }
    let current = fs::read(twin.gitvane_path.join(FILE)).unwrap();
    for _ in 0..2 {
        ours(&twin.gitvane_path);
        real_git(&twin.git_path, &["rerere"]);
        assert_eq!(fs::read(twin.gitvane_path.join(FILE)).unwrap(), current);
        assert!(twin.gitvane.index().unwrap().has_conflicts());
        assert!(cache(&twin.git).keys().any(|path| path.file_name().unwrap() == "preimage.1"));
        assert_same(&twin);
    }
}

#[test]
fn linked_worktrees_share_the_cache_but_keep_their_own_merge_rr() {
    let twin = twins("rerere-linked");
    let root = twin.gitvane_path.parent().unwrap();
    let ours_linked = root.join("ours-linked");
    let git_linked = root.join("git-linked");
    for (main, linked) in [(&twin.gitvane_path, &ours_linked), (&twin.git_path, &git_linked)] {
        real_git(main, &["worktree", "add", "--detach", linked.to_str().unwrap(), "HEAD"]);
        conflict(linked);
    }
    ours(&ours_linked);
    real_git(&git_linked, &["rerere"]);
    let ours_repo = Repository::open(&ours_linked).unwrap();
    let git_repo = Repository::open(&git_linked).unwrap();
    assert!(!cache(&ours_repo).is_empty());
    assert_eq!(cache(&ours_repo), cache(&git_repo));
    assert_eq!(tracking(&ours_repo), tracking(&git_repo));
    assert!(tracking(&twin.gitvane).is_none());
    assert!(tracking(&twin.git).is_none());
    assert_ne!(ours_repo.path(), ours_repo.commondir());
}

#[test]
fn oversized_cache_images_leave_the_original_conflict_untouched() {
    let twin = twins("rerere-bounded");
    conflict(&twin.gitvane_path);
    ours(&twin.gitvane_path);
    let population = cache(&twin.gitvane);
    assert!(!population.is_empty());
    let relative = population.keys().next().unwrap();
    let preimage = twin.gitvane.commondir().join("rr-cache").join(relative);
    let oversized = fs::File::create(preimage.with_file_name("postimage")).unwrap();
    oversized.set_len(32 * 1024 * 1024).unwrap();
    fs::remove_file(twin.gitvane.path().join("MERGE_RR")).unwrap();
    let before = fs::read(twin.gitvane_path.join(FILE)).unwrap();
    ours(&twin.gitvane_path);
    assert_eq!(fs::read(twin.gitvane_path.join(FILE)).unwrap(), before);
    assert!(twin.gitvane.index().unwrap().has_conflicts());
    assert_eq!(oversized.metadata().unwrap().len(), 32 * 1024 * 1024);
}

#[test]
fn rerere_runs_without_git_on_path() {
    const CHILD: &str = "GITVANE_RERERE_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = PathBuf::from(path);
        ours(&path);
        assert_eq!(fs::read_to_string(path.join(FILE)).unwrap(), RESOLUTION);
        assert!(!Repository::open(path).unwrap().index().unwrap().has_conflicts());
        return;
    }
    let twin = twins("rerere-no-git");
    conflict(&twin.gitvane_path);
    ours(&twin.gitvane_path);
    let population = cache(&twin.gitvane);
    assert!(!population.is_empty());
    let relative = population.keys().next().unwrap();
    let preimage = twin.gitvane.commondir().join("rr-cache").join(relative);
    fs::write(preimage.with_file_name("postimage"), RESOLUTION).unwrap();
    fs::remove_file(twin.gitvane.path().join("MERGE_RR")).unwrap();
    twin.gitvane.config().unwrap().set_bool("rerere.autoUpdate", true).unwrap();
    let programs = twin.gitvane_path.join("programs");
    fs::create_dir(&programs).unwrap();
    crate::common::script_fixture::write_executable(
        &programs.join("git"),
        "#!/bin/sh\nprintf '%s\\n' started > \"$GITVANE_RERERE_SENTINEL\"\nexit 1\n",
    );
    let sentinel = twin.gitvane_path.join("git-started");
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "rerere_twin::rerere_runs_without_git_on_path", "--nocapture"])
        .env(CHILD, &twin.gitvane_path)
        .env("PATH", &programs)
        .env("GITVANE_RERERE_SENTINEL", &sentinel);
    crate::common::git_twin::apply_fixed_environment(&mut command);
    let output = command.output().unwrap();
    crate::common::git_twin::assert_child_succeeded(&output);
    assert!(!sentinel.exists());
    assert_eq!(fs::read_to_string(twin.gitvane_path.join(FILE)).unwrap(), RESOLUTION);
}
