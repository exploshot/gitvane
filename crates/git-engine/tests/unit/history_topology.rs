use super::*;

const ID: &str = "1111111111111111111111111111111111111111";
const PARENT: &str = "2222222222222222222222222222222222222222";
const BODY_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/body-shim.sh");
const BODY_FILE: &str = "fake-git.body";

fn program(body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fake-git");
    let body_path = directory.path().join(BODY_FILE);
    std::fs::write(&body_path, body).unwrap();
    std::os::unix::fs::symlink(BODY_SHIM, &path).unwrap();
    assert!(!std::fs::read(&body_path).unwrap().is_empty());
    assert_eq!(std::fs::metadata(&body_path).unwrap().permissions().mode() & 0o111, 0);
    assert_eq!(std::fs::read_link(&path).unwrap(), Path::new(BODY_SHIM));
    (directory, path)
}

#[test]
fn body_writer_can_remain_open_while_shim_executes() {
    let (directory, executable) = program("printf 'ready\\n'");
    let writer =
        std::fs::OpenOptions::new().write(true).open(directory.path().join(BODY_FILE)).unwrap();

    let output = Command::new(executable).output().unwrap();

    assert!(output.status.success());
    assert_eq!(output.stdout, b"ready\n");
    drop(writer);
}

#[test]
fn metadata_parser_preserves_signed_time_and_ordered_parents() {
    let (id, entry) = parse_topology(format!("-120 {ID} {PARENT}").as_bytes()).unwrap();
    assert_eq!(id, oid(ID).unwrap());
    assert_eq!(entry.timestamp, -120);
    assert_eq!(entry.parents, vec![oid(PARENT).unwrap()]);
    for malformed in [
        format!("wrong {ID}"),
        format!("12 {ID} {ID}"),
        format!("12 {ID} {PARENT} {PARENT}"),
        format!("12 {ID} "),
        "12 bad".to_owned(),
    ] {
        assert!(parse_topology(malformed.as_bytes()).is_err(), "{malformed}");
    }
    let large_valid = format!(
        "1 {ID} {}",
        (2..4100).map(|index| format!("{index:040x}")).collect::<Vec<_>>().join(" ")
    );
    assert_eq!(parse_topology(large_valid.as_bytes()).unwrap().1.parents.len(), 4098);
    let excessive = format!(
        "1 {ID} {}",
        (2..MAX_PARENTS + 3).map(|index| format!("{index:040x}")).collect::<Vec<_>>().join(" ")
    );
    assert!(
        matches!(parse_topology(excessive.as_bytes()), Err(Error::Validation { reason }) if reason.contains("parent limit"))
    );
}

#[test]
fn size_parser_refuses_missing_wrong_type_and_oversized_objects() {
    assert_eq!(
        parse_size(format!("{ID} commit {MAX_OBJECT}").as_bytes()).unwrap(),
        oid(ID).unwrap()
    );
    for malformed in [
        format!("{ID} missing"),
        format!("{ID} blob 1"),
        format!("{ID} commit -1"),
        format!("{ID} commit {}", MAX_OBJECT + 1),
        format!("{ID} commit 2 extra"),
    ] {
        assert!(parse_size(malformed.as_bytes()).is_err(), "{malformed}");
    }
}

#[test]
fn two_processes_require_exact_size_coverage_and_success() {
    let body = format!(
        "cat >/dev/null\ncase \"$*\" in\n *rev-list*) printf '123 {ID}\\n' ;;\n *) printf '{ID} commit 20\\n' ;;\nesac"
    );
    let (directory, executable) = program(&body);
    let rows =
        read_with_program(directory.path(), None, &[oid(ID).unwrap()], &mut || Ok(()), &executable)
            .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[&oid(ID).unwrap()].timestamp, 123);
    for output in [
        String::new(),
        format!("{PARENT} commit 20\\n"),
        format!("{ID} commit 20\\n{ID} commit 20\\n"),
    ] {
        let body = format!(
            "cat >/dev/null\ncase \"$*\" in\n *rev-list*) printf '123 {ID}\\n' ;;\n *) printf '{output}' ;;\nesac"
        );
        let (directory, executable) = program(&body);
        assert!(
            read_with_program(
                directory.path(),
                None,
                &[oid(ID).unwrap()],
                &mut || Ok(()),
                &executable
            )
            .is_err()
        );
    }
}

#[test]
fn process_rejects_truncated_nonzero_and_excessive_diagnostic_streams() {
    for body in [
        "cat >/dev/null; printf incomplete".to_owned(),
        "cat >/dev/null; exit 7".to_owned(),
        format!("cat >/dev/null; head -c {} /dev/zero >&2", MAX_STDERR + 1),
        format!("cat >/dev/null; head -c {} /dev/zero", MAX_LINE + 1),
    ] {
        let (directory, executable) = program(&body);
        assert!(
            stream(
                &executable,
                directory.path(),
                None,
                &[],
                std::iter::empty(),
                &mut || Ok(()),
                |_| Ok(())
            )
            .is_err()
        );
    }
}

#[test]
fn cancellation_kills_and_reaps_process_before_returning() {
    let (directory, executable) = program(
        r#"printf '%s\n' "$$" > "$3/worker.pid"; cat >/dev/null; while :; do sleep 1; done"#,
    );
    let marker = directory.path().join("worker.pid");
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = stream(
        &executable,
        directory.path(),
        None,
        &[],
        std::iter::empty(),
        &mut || {
            if Instant::now() >= deadline {
                return Err(invalid("fixture child failed to start"));
            }
            if marker.exists() { Err(invalid("revoked fixture admission")) } else { Ok(()) }
        },
        |_| Ok(()),
    );
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == "revoked fixture admission")
    );
    let worker = std::fs::read_to_string(marker).unwrap();
    let alive =
        Command::new("kill").args(["-0", worker.trim()]).stderr(Stdio::null()).status().unwrap();
    assert!(!alive.success(), "cancelled metadata child must be reaped");
}

#[test]
fn successful_drained_child_keeps_group_ownership_until_cleanup() {
    let (directory, executable) = program("cat >/dev/null; printf 'complete\\n'");
    let mut child = Command::new(executable)
        .current_dir(directory.path())
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = Vec::new();
    let result = drive(&mut child, std::iter::empty(), &mut || Ok(()), |line| {
        lines.push(line.to_vec());
        Ok(())
    });
    assert!(result.is_ok());
    assert_eq!(lines, vec![b"complete".to_vec()]);
    cleanup(&mut child, signal_history_group).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(matches!(
        waitid(WaitId::Pid(pid(&child).unwrap()), WaitIdOptions::EXITED | WaitIdOptions::NOHANG),
        Err(Errno::CHILD)
    ));
}

#[test]
fn aborted_group_permission_failure_is_preserved_after_direct_child_reap() {
    let (_directory, executable) = program("exec sleep 30");
    let mut child = Command::new(executable).process_group(0).spawn().unwrap();
    let expected = pid(&child).unwrap();
    let signalled = std::cell::Cell::new(false);
    let result = cleanup(&mut child, |group| {
        assert_eq!(group, expected);
        signalled.set(true);
        Err(fault(Errno::PERM))
    });
    assert!(signalled.get());
    assert!(matches!(result, Err(Error::Git { operation: OPERATION, detail })
        if detail.contains("history process cleanup") && detail.contains("Operation not permitted")));
    assert!(!child.wait().unwrap().success());
    assert!(matches!(
        waitid(WaitId::Pid(expected), WaitIdOptions::EXITED | WaitIdOptions::NOHANG),
        Err(Errno::CHILD)
    ));
}

#[test]
fn graph_eligibility_keeps_shallow_and_graft_reads_on_raw_path() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    assert!(!eligible(&repo, false).unwrap());
    std::fs::create_dir_all(repo.path().join("objects/info")).unwrap();
    std::fs::write(repo.path().join("objects/info/commit-graph"), b"fixture presence").unwrap();
    assert!(eligible(&repo, false).unwrap());
    assert!(!eligible(&repo, true).unwrap());
    std::fs::create_dir_all(repo.path().join("info")).unwrap();
    std::fs::write(repo.path().join("info/grafts"), ID).unwrap();
    assert!(!eligible(&repo, false).unwrap());
}

#[test]
fn group_membership_requires_exactly_the_retained_leader() {
    let group = Pid::from_raw(123).unwrap();
    let mut observed = 0;
    for (bytes, members, expected) in [
        (-1, [123, 0], false),
        (0, [123, 0], false),
        (1, [123, 0], false),
        (4, [124, 0], false),
        (8, [123, 124], false),
        (4, [123, 0], true),
    ] {
        assert_eq!(sole_retained_member(group, bytes, &members), expected);
        observed += 1;
    }
    assert_eq!(observed, 6);
}

#[cfg(target_os = "macos")]
#[test]
fn exited_leader_with_closed_pipe_descendant_still_cleans_the_group() {
    let (directory, executable) = program("sleep 30 </dev/null >/dev/null 2>&1 & echo $!");
    let mut child = Command::new(executable)
        .current_dir(directory.path())
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut descendants = Vec::new();
    drive(&mut child, std::iter::empty(), &mut || Ok(()), |line| {
        let raw = std::str::from_utf8(line).map_err(fault)?.parse::<i32>().map_err(fault)?;
        descendants.push(Pid::from_raw(raw).ok_or_else(|| invalid("invalid fixture PID"))?);
        Ok(())
    })
    .unwrap();
    assert_eq!(descendants.len(), 1);
    assert!(!retained_zombie_only(pid(&child).unwrap()).unwrap());
    cleanup(&mut child, signal_history_group).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match rustix::process::test_kill_process(descendants[0]) {
            Err(Errno::SRCH) => break,
            Ok(()) | Err(Errno::PERM) if Instant::now() < deadline => {
                std::thread::sleep(POLL);
            }
            other => panic!("closed-pipe descendant survived cleanup: {other:?}"),
        }
    }
}

#[test]
fn real_commit_graph_fast_path_matches_raw_order_and_parent_edges() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature =
        git2::Signature::new("Fixture", "fixture@example.test", &git2::Time::new(123, 0)).unwrap();
    let root =
        repo.commit(Some("refs/heads/main"), &signature, &signature, "root", &tree, &[]).unwrap();
    let parent = repo.find_commit(root).unwrap();
    let left = repo
        .commit(Some("refs/heads/main"), &signature, &signature, "left", &tree, &[&parent])
        .unwrap();
    let right = repo
        .commit(Some("refs/heads/side"), &signature, &signature, "right", &tree, &[&parent])
        .unwrap();
    let merge = repo
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "merge",
            &tree,
            &[&repo.find_commit(left).unwrap(), &repo.find_commit(right).unwrap()],
        )
        .unwrap();
    let replacement = repo.commit(None, &signature, &signature, "replacement", &tree, &[]).unwrap();
    repo.reference(&format!("refs/replace/{merge}"), replacement, false, "fixture").unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let snapshot =
        crate::capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let collect = || {
        let mut result = Vec::new();
        crate::stream_commit_history(
            &snapshot,
            1,
            || Ok(()),
            |_, batch| {
                result.extend_from_slice(batch);
                Ok(())
            },
        )
        .unwrap();
        result
    };
    let expected = collect();
    assert_eq!(expected.len(), 4);
    let status = Command::new("git")
        .arg("--no-replace-objects")
        .arg("-C")
        .arg(directory.path())
        .args(["commit-graph", "write", "--reachable"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(eligible(&repo, false).unwrap());
    assert_eq!(serde_json::to_value(collect()).unwrap(), serde_json::to_value(&expected).unwrap());
    std::fs::write(repo.path().join("shallow"), format!("{merge}\n")).unwrap();
    assert_eq!(serde_json::to_value(collect()).unwrap(), serde_json::to_value(&expected).unwrap());
    std::fs::remove_file(repo.path().join("shallow")).unwrap();
    std::fs::write(repo.path().join("info/grafts"), format!("{merge}\n")).unwrap();
    let metadata = read_with_program(
        repo.path(),
        repo.workdir(),
        &[merge, right],
        &mut || Ok(()),
        Path::new("git"),
    )
    .unwrap();
    assert_eq!(metadata[&merge].parents, vec![left, right]);
    assert_eq!(metadata.len(), 4);
}

#[test]
fn cached_metadata_cannot_validate_changed_time_parents_or_body() {
    let bytes = b"immutable fixture object";
    let id = Oid::hash_object(ObjectType::Commit, bytes).unwrap();
    let parents = vec![oid(PARENT).unwrap()];
    let fingerprint = parent_fingerprint(&parents).unwrap();
    validate_object(id, bytes, 123, &parents, Some(123), fingerprint).unwrap();
    assert!(validate_object(id, bytes, 124, &parents, Some(123), fingerprint).is_err());
    assert!(validate_object(id, bytes, 123, &[], Some(123), fingerprint).is_err());
    assert!(validate_object(id, b"changed body", 123, &parents, Some(123), fingerprint).is_err());
}

#[test]
fn graph_preparation_rejects_oversized_object_before_population_callback() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature =
        git2::Signature::new("Fixture", "fixture@example.test", &git2::Time::new(123, 0)).unwrap();
    repo.commit(
        Some("refs/heads/main"),
        &signature,
        &signature,
        &"x".repeat(MAX_OBJECT as usize + 1),
        &tree,
        &[],
    )
    .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let snapshot =
        crate::capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    assert!(
        Command::new("git")
            .arg("--no-replace-objects")
            .arg("-C")
            .arg(directory.path())
            .args(["commit-graph", "write", "--reachable"])
            .status()
            .unwrap()
            .success()
    );
    assert!(eligible(&repo, false).unwrap());
    let result = crate::stream_commit_history_with_progress(
        &snapshot,
        1,
        || Ok(()),
        |_| panic!("oversized metadata must not publish population"),
        |_, _| panic!("oversized metadata must not emit"),
    );
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason.contains("bounded batch payload"))
    );
}

#[test]
fn executable_discovery_requires_an_existing_regular_executable() {
    let directory = tempfile::tempdir().unwrap();
    let absent = directory.path().join("absent");
    let plain = directory.path().join("plain");
    std::fs::write(&plain, b"not executable").unwrap();
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        discover_executable(
            [
                Path::new(""),
                Path::new("relative/git"),
                absent.as_path(),
                plain.as_path(),
                directory.path()
            ]
            .into_iter()
        )
        .unwrap()
        .is_none()
    );
    let candidate = native_fixture(directory.path(), "native-git");
    assert_eq!(
        discover_executable([absent.as_path(), candidate.as_path()].into_iter()).unwrap(),
        Some(std::fs::canonicalize(candidate).unwrap())
    );
}

fn executable_fixture(directory: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = directory.join(name);
    std::fs::write(&path, bytes).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn native_fixture(directory: &Path, name: &str) -> PathBuf {
    let mut image = NATIVE_IMAGE_MAGIC[0].to_vec();
    image.extend_from_slice(b"fixture image");
    executable_fixture(directory, name, &image)
}

#[test]
fn executable_discovery_skips_scripts_that_cannot_run_in_the_hermetic_environment() {
    let directory = tempfile::tempdir().unwrap();
    let wrappers = [
        executable_fixture(directory.path(), "env-script", b"#!/usr/bin/env python3\nexit 0\n"),
        executable_fixture(directory.path(), "shell-script", b"#!/bin/sh\nexec git \"$@\"\n"),
        executable_fixture(directory.path(), "truncated", &NATIVE_IMAGE_MAGIC[0][..1]),
    ];
    let native = native_fixture(directory.path(), "native-git");
    let runnable = wrappers
        .iter()
        .filter(|wrapper| {
            let metadata = std::fs::metadata(wrapper).unwrap();
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        })
        .count();
    assert!(runnable > 0);
    assert_eq!(runnable, wrappers.len());
    assert!(discover_executable(wrappers.iter().map(PathBuf::as_path)).unwrap().is_none());
    assert_eq!(
        discover_executable(wrappers.iter().chain([&native]).map(PathBuf::as_path)).unwrap(),
        Some(std::fs::canonicalize(&native).unwrap())
    );
}

#[test]
fn failed_process_reports_exit_status_and_stderr() {
    const DIAGNOSTIC: &str = "env: 'python3': No such file or directory";
    let (directory, executable) =
        program(&format!("cat >/dev/null; printf '%s\\n' \"{DIAGNOSTIC}\" >&2; exit 127"));
    let result = stream(
        &executable,
        directory.path(),
        None,
        &[],
        std::iter::empty(),
        &mut || Ok(()),
        |_| Ok(()),
    );
    let error = result.unwrap_err();
    let rendered = error.to_string();
    assert!(
        matches!(&error, Error::GitExit { operation: OPERATION, exit_code: 127, stderr, .. }
            if stderr == DIAGNOSTIC),
        "{error:?}"
    );
    assert_eq!(
        rendered,
        format!("git operation '{OPERATION}' exited with status 127: {DIAGNOSTIC}")
    );
    assert!(!rendered.contains("validation rejected input"));
}

#[test]
fn signalled_process_reports_the_signal_and_stderr() {
    let (directory, executable) =
        program("cat >/dev/null; printf 'terminating\\n' >&2; kill -9 $$");
    let result = stream(
        &executable,
        directory.path(),
        None,
        &[],
        std::iter::empty(),
        &mut || Ok(()),
        |_| Ok(()),
    );
    assert!(
        matches!(&result, Err(Error::Git { operation: OPERATION, detail })
            if detail.contains("signal 9") && detail.ends_with("terminating")),
        "{result:?}"
    );
}

#[test]
fn executable_discovery_skips_an_unreadable_candidate() {
    let directory = tempfile::tempdir().unwrap();
    let unreadable = executable_fixture(directory.path(), "unreadable-git", b"#!/bin/sh\n");
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o111)).unwrap();
    let native = native_fixture(directory.path(), "native-git");
    let expected = match std::fs::File::open(&unreadable) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => ImageKind::Unreadable,
        Ok(_) => ImageKind::Foreign,
        Err(error) => panic!("unexpected fixture open failure: {error}"),
    };
    assert_eq!(image_kind(&unreadable).unwrap(), expected);
    assert_eq!(image_kind(&native).unwrap(), ImageKind::Native);
    assert_eq!(
        discover_executable([unreadable.as_path(), native.as_path()].into_iter()).unwrap(),
        Some(std::fs::canonicalize(&native).unwrap())
    );
}

#[test]
fn failed_process_keeps_exit_status_and_a_truncated_stderr_prefix() {
    let excess = MAX_STDERR + CHUNK;
    let (directory, executable) =
        program(&format!("cat >/dev/null; yes x | head -c {excess} >&2; exit 3"));
    let result = stream(
        &executable,
        directory.path(),
        None,
        &[],
        std::iter::empty(),
        &mut || Ok(()),
        |_| Ok(()),
    );
    assert!(
        matches!(&result, Err(Error::GitExit { operation: OPERATION, exit_code: 3, stderr, .. })
            if stderr.starts_with('x')
                && stderr.ends_with(STDERR_TRUNCATED)
                && stderr.len() <= MAX_STDERR + STDERR_TRUNCATED.len()),
        "{result:?}"
    );
}
