#[cfg(unix)]
mod submodules {
    #[allow(dead_code)]
    mod limits {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/submodules/limits.rs"));
    }

    #[allow(dead_code)]
    mod safe_read {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/submodules/safe_read.rs"));
    }

    use std::os::unix::fs::symlink;

    use safe_read::{BoundedRead, Located, OpenMode, Resolver, read_bounded};

    const GITMODULES: &str = ".gitmodules";

    #[test]
    fn writable_resolver_refuses_replaced_symlink() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let target = directory.path().join("target");
        std::fs::write(&target, b"outside").expect("write target");
        let metadata = directory.path().join(GITMODULES);
        std::fs::write(&metadata, b"inside").expect("write metadata");
        std::fs::remove_file(&metadata).expect("remove metadata");
        symlink(&target, &metadata).expect("replace metadata with symlink");

        let mut resolver = Resolver::new(directory.path());
        assert!(matches!(
            resolver.locate(GITMODULES, OpenMode::ReadWrite),
            Located::Symlink | Located::Refused
        ));
        assert_eq!(std::fs::read(&target).expect("read target"), b"outside");
    }

    #[test]
    fn writable_handle_still_obeys_gitmodules_byte_limit() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let length = limits::MAX_GITMODULES_BYTES + 1;
        std::fs::write(
            directory.path().join(GITMODULES),
            vec![b'a'; usize::try_from(length).expect("limit fits usize")],
        )
        .expect("write metadata");

        let mut resolver = Resolver::new(directory.path());
        let Located::Opened(file) = resolver.locate(GITMODULES, OpenMode::ReadWrite) else {
            panic!("writable handle was unavailable");
        };
        let bounded =
            read_bounded(&file, limits::MAX_GITMODULES_BYTES, &|| Ok(())).expect("bounded read");
        assert!(matches!(bounded, BoundedRead::TooLarge));
    }
}
