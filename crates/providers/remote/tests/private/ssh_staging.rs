use super::*;
fn trust() -> Trust {
    Trust {
        executable: "/usr/bin/ssh".into(),
        known_hosts: "/home/fixture/known_hosts".into(),
        host: "fixture.example.test".to_owned(),
        user: None,
        port: 22,
    }
}
#[test]
fn capabilities_refuse_malformed_schema_fields_paths_uid_and_architecture() {
    let valid = "GITVANE_HOST_V1\nx86_64\n1000\n/home/fixture\n/tmp/gv-1000\n";
    let parsed = decode_capabilities(valid.as_bytes(), trust()).unwrap();
    assert_eq!(parsed.uid, 1000);
    let candidates = [
        valid.replace("HOST_V1", "HOST_V2"),
        valid.replace("x86_64", "unknown"),
        valid.replace("\n1000\n", "\n01000\n"),
        valid.replace("/home/fixture", "/home/../fixture"),
        valid.replace("/tmp/gv-1000", "/tmp/other"),
        format!("banner\n{valid}"),
        format!("{valid}extra\n"),
        valid.trim_end().to_owned(),
    ];
    let outcomes: Vec<_> = candidates
        .iter()
        .map(|candidate| decode_capabilities(candidate.as_bytes(), trust()).is_err())
        .collect();
    assert_eq!(outcomes.len(), 8);
    for failed in outcomes {
        assert!(failed);
    }
}
#[test]
fn complete_inode_records_remain_available_when_probe_output_is_invalid() {
    let (directory, file, probe) =
        decode_stage(b"GITVANE_STAGE_V1\n1:2\n1:3\ninvalid probe").unwrap();
    assert_eq!([directory, file], ["1:2", "1:3"]);
    assert!(matches!(
        probe,
        Err(Error::Io { phase: Phase::Upload, operation: "staging_probe", .. })
    ));
    let candidates: [&[u8]; 4] = [
        b"",
        b"GITVANE_STAGE_V1\n1:2\n",
        b"GITVANE_STAGE_V1\nwrong\n1:3\n{}",
        b"GITVANE_STAGE_V1\n1:2\n1:3:4\n{}",
    ];
    let outcomes: Vec<_> = candidates.iter().map(|value| decode_stage(value).is_err()).collect();
    assert_eq!(outcomes.len(), 4);
    for failed in outcomes {
        assert!(failed);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn closed_result_receiver_joins_actual_staged_owner_cleanup() {
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    let directory = home.join(".gitvane-stage-fixture");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let executable = directory.join("gitvane-daemon");
    fs::write(&executable, b"fixture artifact").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let bundle = root.path().join("bundle");
    fs::create_dir(&bundle).unwrap();
    fs::write(bundle.join("gitvane-daemon"), b"fixture artifact").unwrap();
    let target = match std::env::consts::ARCH {
        "aarch64" => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        "x86_64" => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
        _ => panic!("fixture requires a supported architecture"),
    };
    let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon",
        "binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION,
        "target":target,"byteLength":16,"sha256":format!("{:x}",Sha256::digest(b"fixture artifact"))});
    fs::write(bundle.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    let artifact = Arc::new(
        crate::verify_daemon_artifact_bundle(&bundle, target, env!("CARGO_PKG_VERSION")).unwrap(),
    );
    let shim = root.path().join("fake-ssh");
    fs::write(&shim, format!("#!/bin/sh\nfor argument do remote=$argument; done\nHOME={} exec /bin/sh -c \"$remote\"\n",quote(home.to_str().unwrap()))).unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    let mut trust = trust();
    trust.executable = shim;
    let uid = rustix::process::geteuid().as_raw();
    let capabilities = SshHostCapabilities {
        trust,
        target,
        uid,
        home: home.to_str().unwrap().to_owned(),
        runtime: format!("/tmp/gv-{uid}"),
    };
    let dir_metadata = fs::symlink_metadata(&directory).unwrap();
    let file_metadata = fs::symlink_metadata(&executable).unwrap();
    let staged = StagedDaemon {
        lease: Some(Lease {
            capabilities,
            directory: directory.to_str().unwrap().to_owned(),
            directory_identity: format!("{}:{}", dir_metadata.dev(), dir_metadata.ino()),
            file_identity: format!("{}:{}", file_metadata.dev(), file_metadata.ino()),
            artifact,
            runtime_handle: tokio::runtime::Handle::current(),
        }),
    };
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    let (sender, receiver) = oneshot::channel();
    drop(receiver);
    deliver_staged(sender, Ok(staged)).await.unwrap();
    assert!(!directory.exists());
    assert_eq!(fs::read_dir(&bundle).unwrap().count(), 2);
}

#[test]
fn secondary_failures_preserve_primary_cancellation_exit_and_both_reader_errors() {
    let cases = [
        Error::Cancelled,
        Error::Timeout { phase: Phase::Upload },
        Error::Exited { phase: Phase::Upload, code: Some(42) },
    ];
    let outcomes: Vec<_> = cases
        .into_iter()
        .map(|primary| {
            let first = append_error(
                Err(primary),
                io(Phase::Upload, "upload_stdin", std::io::Error::other("writer failed")),
            );
            let second = append_error(
                Err(first),
                io(Phase::Upload, "read_output", std::io::Error::other("stdout failed")),
            );
            append_error(
                Err(second),
                io(Phase::Upload, "read_output", std::io::Error::other("stderr failed")),
            )
        })
        .collect();
    assert_eq!(outcomes.len(), 3);
    for error in outcomes {
        match error {
            Error::CleanupFailed { primary, cleanup } => {
                assert!(matches!(*cleanup, Error::Io { operation: "read_output", .. }));
                match *primary {
                    Error::CleanupFailed { primary, cleanup } => {
                        assert!(matches!(*cleanup, Error::Io { operation: "read_output", .. }));
                        match *primary {
                            Error::CleanupFailed { primary, cleanup } => {
                                assert!(matches!(
                                    *cleanup,
                                    Error::Io { operation: "upload_stdin", .. }
                                ));
                                assert!(matches!(
                                    *primary,
                                    Error::Cancelled
                                        | Error::Timeout { .. }
                                        | Error::Exited { code: Some(42), .. }
                                ));
                            }
                            _ => panic!("writer failure discarded primary"),
                        }
                    }
                    _ => panic!("stdout failure discarded primary"),
                }
            }
            _ => panic!("stderr failure discarded primary"),
        }
    }
}

#[test]
fn binary_or_truncated_utf8_probe_tail_keeps_complete_ascii_identity_records() {
    let tails: [&[u8]; 2] = [b"\xff", b"{\"version\":\"\xe2\x82"];
    let outcomes: Vec<_> = tails
        .iter()
        .map(|tail| {
            let mut bytes = b"GITVANE_STAGE_V1\n1:2\n1:3\n".to_vec();
            bytes.extend_from_slice(tail);
            let (directory, file, probe) = decode_stage(&bytes).unwrap();
            assert_eq!([directory, file], ["1:2", "1:3"]);
            matches!(probe, Err(Error::Io { phase: Phase::Upload, operation: "staging_probe", .. }))
        })
        .collect();
    assert_eq!(outcomes.len(), 2);
    for failed in outcomes {
        assert!(failed);
    }
}
