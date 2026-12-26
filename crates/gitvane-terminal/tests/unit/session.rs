fn process_of(session: &Session) -> Pid {
    match &session.shared.peer {
        Peer::Process(child_pid) => *child_pid,
        Peer::Channel { .. } => panic!("the terminal has no local process"),
    }
}

mod lifecycle {
    use std::os::fd::{AsFd, AsRawFd};
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::{Session, SessionEndReason, SpawnRequest, process_of};
    use crate::shell::ResolvedShell;
    use crate::snapshot::ScreenSnapshot;

    const DEADLINE: Duration = Duration::from_secs(10);

    struct Fixture {
        session: Session,
        directory: tempfile::TempDir,
    }

    fn scratch() -> tempfile::TempDir {
        tempfile::Builder::new().prefix("terminal-test-").tempdir().unwrap()
    }

    fn request(directory: &Path) -> SpawnRequest {
        SpawnRequest {
            directory: directory.to_path_buf(),
            size: crate::size(),
            descriptor_limit: Some(64),
            environment: vec![
                ("PATH".into(), std::env::var_os("PATH").expect("test process needs PATH")),
                ("HOME".into(), directory.join("no-home").to_str().unwrap().into()),
                ("PS1".into(), std::ffi::OsString::new()),
                ("PS2".into(), std::ffi::OsString::new()),
            ],
            shell: None,
            agent_folder: Default::default(),
        }
    }

    fn shell() -> ResolvedShell {
        ResolvedShell { executable: "/bin/sh".into(), arg0: "sh".into() }
    }

    impl Fixture {
        fn new() -> Self {
            let directory = scratch();
            let session = Session::spawn_resolved(request(directory.path()), shell()).unwrap();
            let fixture = Self { session, directory };
            fixture.command("command -v stty >/dev/null || { printf 'MISSING_STTY4378\\n'; exit 127; }; stty -echo || exit 127; printf '\\122\\105\\101\\104\\131\\064\\063\\067\\070\\n'");
            fixture.wait_text("READY4378");
            fixture
        }

        fn command(&self, command: &str) {
            self.session.paste_confirmed(&format!("{command}\n")).unwrap();
        }

        fn text(&self) -> String {
            let mut snapshot = ScreenSnapshot::default();
            self.session.snapshot(&mut snapshot);
            snapshot.cells.iter().map(|cell| cell.glyph).collect()
        }

        fn wait_text(&self, needle: &str) {
            let began = Instant::now();
            while !self.text().contains(needle) {
                assert!(
                    !self.session.shared.child.lock().io_finished,
                    "shell ended waiting for {needle}: {}",
                    self.text()
                );
                assert!(began.elapsed() < DEADLINE, "missing {needle}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn finish(&self) {
            let closing = self.session.close();
            let began = Instant::now();
            while !closing.is_finished() {
                assert!(began.elapsed() < DEADLINE);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(self.session.shared.controller.lock().is_none());
            assert_eq!(
                unsafe {
                    libc::waitpid(
                        process_of(&self.session).as_raw_pid(),
                        std::ptr::null_mut(),
                        libc::WNOHANG,
                    )
                },
                -1
            );
            assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let closing = self.session.close();
            let began = Instant::now();
            while !closing.is_finished() && began.elapsed() < DEADLINE {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    #[ignore = "subprocess helper"]
    fn child_inspection_entry() {
        let mode =
            std::env::var("TERMINAL_INSPECTION").expect("inspection helper requires its mode");
        assert_eq!(mode, "inspect");
        assert_eq!(unsafe { libc::isatty(0) }, 1);
        assert_eq!(unsafe { libc::getsid(0) }, unsafe { libc::getppid() });
        assert_eq!(unsafe { libc::tcgetpgrp(0) }, unsafe { libc::getpgrp() });
        let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
        assert_eq!(limit.current, Some(64));
        let leaked: i32 = std::env::var("TERMINAL_LEAK_DESCRIPTOR").unwrap().parse().unwrap();
        assert_eq!(unsafe { libc::fcntl(leaked, libc::F_GETFD) }, -1);
        for descriptor in 3..64 {
            assert_eq!(unsafe { libc::fcntl(descriptor, libc::F_GETFD) }, -1);
        }
        let names = [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CEILING_DIRECTORIES",
            "GIT_GRAFT_FILE",
            "GIT_NAMESPACE",
            "GIT_PREFIX",
            "GIT_SHALLOW_FILE",
            "GITVANE_ONE",
            "GITVANE_TWO",
            "XDG_ACTIVATION_TOKEN",
            "DESKTOP_STARTUP_ID",
            "WINDOWID",
            "TERM_SESSION_ID",
            "COLUMNS",
            "LINES",
            "TMUX",
            "TMUX_PANE",
            "KITTY_WINDOW_ID",
            "KITTY_LISTEN_ON",
            "WEZTERM_PANE",
            "ITERM_SESSION_ID",
            "COLORFGBG",
            "TERMINFO",
            "TERMINFO_DIRS",
        ];
        let mut names_checked = 0;
        for name in names {
            names_checked += 1;
            assert!(std::env::var_os(name).is_none(), "{name}");
        }
        assert!(names_checked > 0);
        assert_eq!(std::env::var_os("PATH"), std::env::var_os("TERMINAL_EXPECTED_PATH"));
        use std::os::unix::ffi::OsStringExt;
        assert_eq!(
            std::env::var_os("TERMINAL_NON_UTF8"),
            Some(std::ffi::OsString::from_vec(vec![0xff]))
        );
        assert_eq!(std::env::var("TERM").unwrap(), "xterm-256color");
        assert_eq!(std::env::var("COLORTERM").unwrap(), "truecolor");
        assert_eq!(std::env::var("TERM_PROGRAM").unwrap(), "GitVane");
        assert_eq!(std::env::var("SSH_AUTH_SOCK").unwrap(), "/socket/preserved");
        println!("CHILD_INSPECTED4378");
    }

    #[test]
    fn real_child_has_controlling_terminal_private_mode_environment_and_no_leaked_fds() {
        let directory = scratch();
        let leaked = std::fs::File::open("/dev/null").unwrap();
        assert_eq!(unsafe { libc::fcntl(leaked.as_raw_fd(), libc::F_SETFD, 0) }, 0);
        let mut request = request(directory.path());
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CEILING_DIRECTORIES",
            "GIT_GRAFT_FILE",
            "GIT_NAMESPACE",
            "GIT_PREFIX",
            "GIT_SHALLOW_FILE",
            "GITVANE_ONE",
            "GITVANE_TWO",
            "XDG_ACTIVATION_TOKEN",
            "DESKTOP_STARTUP_ID",
            "WINDOWID",
            "TERM_SESSION_ID",
            "COLUMNS",
            "LINES",
            "TMUX",
            "TMUX_PANE",
            "KITTY_WINDOW_ID",
            "KITTY_LISTEN_ON",
            "WEZTERM_PANE",
            "ITERM_SESSION_ID",
            "COLORFGBG",
            "TERMINFO",
            "TERMINFO_DIRS",
        ] {
            request.environment.push((name.into(), "unsafe".into()));
        }
        request.environment.retain(|(name, _)| name != "PATH");
        request
            .environment
            .push(("TERMINAL_LEAK_DESCRIPTOR".into(), leaked.as_raw_fd().to_string().into()));
        let test_path = std::env::var_os("PATH").expect("test process needs PATH");
        let expected_path = std::env::join_paths(
            std::env::split_paths(&test_path).filter(|path| path.is_absolute()),
        )
        .expect("test PATH must be representable");
        let mut inherited_path = std::ffi::OsString::from(".::relative:");
        inherited_path.push(test_path);
        use std::os::unix::ffi::OsStringExt;
        request.environment.extend([
            ("PATH".into(), inherited_path),
            ("TERMINAL_EXPECTED_PATH".into(), expected_path),
            ("TERMINAL_NON_UTF8".into(), std::ffi::OsString::from_vec(vec![0xff])),
            ("SSH_AUTH_SOCK".into(), "/socket/preserved".into()),
            ("TERMINAL_INSPECTION".into(), "inspect".into()),
        ]);
        let debug = format!("{request:?}");
        assert!(!debug.contains("SSH_AUTH_SOCK") && !debug.contains("/socket/preserved"));
        let session = Session::spawn_resolved(request, shell()).unwrap();
        let fixture = Fixture { session, directory };
        let controller = fixture.session.shared.controller.lock().clone().unwrap();
        let name = rustix::pty::ptsname(controller.as_fd(), Vec::new()).unwrap();
        use std::os::unix::ffi::OsStrExt;
        let metadata = std::fs::metadata(std::ffi::OsStr::from_bytes(name.to_bytes())).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        let executable = std::env::current_exe().unwrap();
        let quoted = executable.to_str().unwrap().replace('\'', "'\\''");
        fixture.command(&format!(
            "'{quoted}' --exact session::lifecycle::child_inspection_entry --ignored --nocapture"
        ));
        fixture.wait_text("CHILD_INSPECTED4378");
        fixture.command("exit 7");
        let began = Instant::now();
        while !fixture.session.is_ended() {
            assert!(began.elapsed() < DEADLINE);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fixture.session.change().ended, Some(SessionEndReason::Exited { code: 7 }));
    }

    #[test]
    fn close_kills_a_shell_ignoring_hup_and_drop_closes_last_handle() {
        let fixture = Fixture::new();
        fixture.command("trap '' HUP; printf 'HUP_IGNORED4378\\n'; while :; do :; done");
        fixture.wait_text("HUP_IGNORED4378");
        let began = Instant::now();
        fixture.finish();
        assert!(began.elapsed() < DEADLINE);
        assert!(fixture.session.send_text("x", true).is_err());
        let directory = scratch();
        let session = Session::spawn_resolved(request(directory.path()), shell()).unwrap();
        let observer = super::ClosingSession { shared: Arc::clone(&session.shared) };
        drop(session);
        let began = Instant::now();
        while !observer.is_finished() {
            assert!(began.elapsed() < DEADLINE);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn nonreading_child_cannot_block_input_and_partial_writes_keep_order() {
        let fixture = Fixture::new();
        fixture.command("stty -echo; printf 'NO_READ4378\\n'; while :; do :; done");
        fixture.wait_text("NO_READ4378");
        let input = vec![b'x'; crate::limits::INPUT_QUEUE_BYTES];
        let began = Instant::now();
        super::write_raw(&fixture.session.shared, &input).unwrap();
        let oversized = "x".repeat(crate::limits::INPUT_QUEUE_BYTES + 1);
        assert!(matches!(
            fixture.session.paste(&oversized, true),
            Err(shared_errors::Error::Terminal {
                reason: shared_errors::TerminalError::InputQueueFull
            })
        ));
        let error = super::write_raw(&fixture.session.shared, &input).unwrap_err();
        assert!(matches!(
            error,
            shared_errors::Error::Terminal { reason: shared_errors::TerminalError::InputQueueFull }
        ));
        assert!(began.elapsed() < Duration::from_secs(1));
        fixture.finish();
        let mut queue = crate::input::InputQueue::default();
        queue.push(b"first").unwrap();
        queue.reply(b"reply".to_vec());
        queue.push(b"last").unwrap();
        let (reader, writer) = rustix::pipe::pipe().unwrap();
        while !queue.is_empty() {
            queue.write(writer.as_fd()).unwrap();
        }
        let mut actual = [0; 14];
        assert_eq!(rustix::io::read(&reader, &mut actual).unwrap(), 14);
        assert_eq!(&actual, b"firstreplylast");
    }

    #[test]
    fn queued_partial_writes_deliver_every_byte_in_order() {
        let (reader, writer) = rustix::pipe::pipe().unwrap();
        for descriptor in [&reader, &writer] {
            let flags = rustix::fs::fcntl_getfl(descriptor).unwrap();
            rustix::fs::fcntl_setfl(descriptor, flags | rustix::fs::OFlags::NONBLOCK).unwrap();
        }
        let expected: Vec<u8> = (0..200_000).map(|index| (index % 251) as u8).collect();
        let mut queue = crate::input::InputQueue::default();
        queue.push(&expected[..100_000]).unwrap();
        queue.reply(b"REPLY".to_vec());
        queue.push(&expected[100_000..]).unwrap();
        let mut received = Vec::new();
        let mut buffer = [0; 257];
        let began = Instant::now();
        while !queue.is_empty() || received.len() < expected.len() + 5 {
            queue.write(writer.as_fd()).unwrap();
            match rustix::io::read(&reader, &mut buffer) {
                Ok(count) => received.extend_from_slice(&buffer[..count]),
                Err(rustix::io::Errno::AGAIN) => {}
                Err(error) => panic!("{error}"),
            }
            assert!(began.elapsed() < DEADLINE);
        }
        let mut ordered = expected[..100_000].to_vec();
        ordered.extend_from_slice(b"REPLY");
        ordered.extend_from_slice(&expected[100_000..]);
        assert_eq!(received, ordered);
    }

    #[test]
    fn background_writer_does_not_keep_io_alive_after_shell_exit() {
        let fixture = Fixture::new();
        fixture.command("(trap '' HUP; sleep 3) & exit 0");
        let began = Instant::now();
        while !fixture.session.shared.child.lock().reaped {
            assert!(began.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(fixture.session.shared.controller.lock().is_none());
    }

    #[test]
    fn agent_worktree_symlinks_and_invalid_sizes_are_rejected() {
        let directory = scratch();
        let refused = directory.path().join(git_engine::AGENT_WORKTREE_DIRECTORY).join("worker");
        std::fs::create_dir_all(&refused).unwrap();
        let link = directory.path().join("linked");
        std::os::unix::fs::symlink(&refused, &link).unwrap();
        for path in [&refused, &link] {
            assert!(Session::spawn_resolved(request(path), shell()).is_err());
        }
        for columns in [0, 1, crate::limits::MAX_COLUMNS + 1] {
            let mut invalid = request(directory.path());
            invalid.size.columns = columns;
            let error =
                Session::spawn_resolved(invalid, shell()).err().expect("invalid grid refused");
            assert_eq!(error.code(), "terminal_invalid_grid_size");
            assert_eq!(error.class(), shared_errors::ErrorClass::InvalidInput);
        }
    }

    #[test]
    fn an_agent_folder_starts_a_shell_only_with_the_host_run_permission() {
        let directory = scratch();
        let folder = directory.path().join(git_engine::AGENT_WORKTREE_DIRECTORY).join("host");
        std::fs::create_dir_all(&folder).unwrap();
        let refused = Session::spawn_resolved(request(&folder), shell()).err().expect("refused");
        assert_eq!(refused.code(), "terminal_directory_unavailable");
        let mut permitted = request(&folder);
        permitted.agent_folder = super::AgentFolderAccess::HostRun;
        Session::spawn_resolved(permitted, shell()).expect("host run folder").close();
    }

    #[test]
    fn public_actions_search_changes_and_resize_work_on_a_real_shell() {
        let fixture = Fixture::new();
        let session = fixture.session.clone();
        assert!(session.running_program().unwrap().is_none());
        assert_eq!(
            session.working_directory().unwrap(),
            fixture.directory.path().canonicalize().unwrap()
        );
        session.set_palette(crate::screen::TerminalPalette::default());
        assert!(session.change().screen_updated);
        assert!(session.paste("printf 'CONFIRMED4378\\n'\n", true).unwrap().is_some());
        let error = session.send_text("one\ntwo", true).unwrap_err();
        assert_eq!(error.code(), "terminal_text_requires_confirmation");
        assert_eq!(error.class(), shared_errors::ErrorClass::InvalidInput);
        session.send_text("printf 'CONFIRMED4378\\n'", true).unwrap();
        session
            .send_key(crate::keys::KeyPress {
                code: crate::keys::KeyCode::Enter,
                modifiers: crate::keys::KeyModifiers::default(),
            })
            .unwrap();
        fixture.wait_text("CONFIRMED4378");
        assert!(
            session
                .find("CONFIRMED4378", crate::screen::FindDirection::Forward, None)
                .unwrap()
                .is_some()
        );
        assert!(
            session
                .find("CONFIRMED4378", crate::screen::FindDirection::Backward, None)
                .unwrap()
                .is_some()
        );
        assert!(
            session.find(&"a".repeat(257), crate::screen::FindDirection::Forward, None).is_err()
        );
        let hit = session
            .find("CONFIRMED4378", crate::screen::FindDirection::Forward, None)
            .unwrap()
            .unwrap();
        assert_eq!(session.search_summary("CONFIRMED4378", Some(hit)).unwrap(), (Some(0), 1));
        assert_eq!(session.search_summary("NEVER_PRINTED_4378", None).unwrap(), (None, 0));
        assert!(session.search_summary(&"a".repeat(257), None).is_err());
        session.select(crate::keys::SelectionChange::Clear).unwrap();
        assert!(session.selected_text().is_none());
        session.scroll(crate::keys::ScrollBy::Top).unwrap();
        session.scroll(crate::keys::ScrollBy::Bottom).unwrap();
        assert!(session.links_in_line(i32::MIN).is_empty());
        for columns in [80, 100, 120] {
            session.resize(crate::session::GridSize { columns, ..crate::size() }).unwrap();
        }
        let began = Instant::now();
        loop {
            let mut snapshot = ScreenSnapshot::default();
            session.snapshot(&mut snapshot);
            if snapshot.columns == 120 {
                break;
            }
            assert!(began.elapsed() < DEADLINE);
            std::thread::sleep(Duration::from_millis(5));
        }
        fixture.finish();
    }

    #[test]
    fn typed_emoji_joiners_are_sent_but_an_embedded_line_break_still_asks_first() {
        let fixture = Fixture::new();
        let family_emoji = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
        assert!(fixture.session.send_text(family_emoji, true).is_ok());
        assert!(matches!(
            fixture.session.send_text("one\ntwo", true),
            Err(shared_errors::Error::Terminal {
                reason: shared_errors::TerminalError::TextRequiresConfirmation
            })
        ));
        fixture.finish();
    }

    #[test]
    fn a_real_paste_of_an_emoji_sequence_skips_the_question_but_a_lone_joiner_still_asks() {
        let fixture = Fixture::new();
        let family_emoji = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
        assert!(fixture.session.paste(family_emoji, true).unwrap().is_none());
        assert!(fixture.session.paste("a\u{200D}b", true).unwrap().is_some());
        assert!(fixture.session.paste("a\u{FE0F}b", true).unwrap().is_some());
        assert!(fixture.session.paste("a\u{200E}b", true).unwrap().is_some());
        fixture.finish();
    }

    #[test]
    fn typed_text_stays_raw_while_a_real_paste_follows_bracketed_paste_mode() {
        let fixture = Fixture::new();
        let session = &fixture.session;
        let enter = || crate::keys::KeyPress {
            code: crate::keys::KeyCode::Enter,
            modifiers: crate::keys::KeyModifiers::default(),
        };
        let end_of_file = || crate::keys::KeyPress {
            code: crate::keys::KeyCode::Char('d'),
            modifiers: crate::keys::KeyModifiers { control: true, ..Default::default() },
        };
        let capture = |label: &str, path: &std::path::Path| {
            session.send_text(&format!("cat > {} ; echo {label}", path.display()), false).unwrap();
            session.send_key(enter()).unwrap();
        };

        let typed_path = fixture.directory.path().join("typed4378.bin");
        capture("TYPED_DONE4378", &typed_path);
        session.send_text("hi", false).unwrap();
        session.send_key(enter()).unwrap();
        session.send_key(end_of_file()).unwrap();
        fixture.wait_text("TYPED_DONE4378");
        assert_eq!(std::fs::read(&typed_path).unwrap(), b"hi\n");

        let unbracketed_path = fixture.directory.path().join("unbracketed4378.bin");
        capture("PLAIN_DONE4378", &unbracketed_path);
        session.paste_confirmed("hi").unwrap();
        session.send_key(enter()).unwrap();
        session.send_key(end_of_file()).unwrap();
        fixture.wait_text("PLAIN_DONE4378");
        assert_eq!(std::fs::read(&unbracketed_path).unwrap(), b"hi\n");

        fixture.command("printf '\\033[?2004h'");
        let began = Instant::now();
        while !fixture
            .session
            .shared
            .screen
            .lock()
            .mode()
            .contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE)
        {
            assert!(began.elapsed() < DEADLINE, "bracketed paste mode never turned on");
            std::thread::sleep(Duration::from_millis(5));
        }

        let bracketed_path = fixture.directory.path().join("bracketed4378.bin");
        capture("WRAPPED_DONE4378", &bracketed_path);
        session.paste_confirmed("hi").unwrap();
        session.send_key(enter()).unwrap();
        session.send_key(end_of_file()).unwrap();
        fixture.wait_text("WRAPPED_DONE4378");
        assert_eq!(std::fs::read(&bracketed_path).unwrap(), b"\x1b[200~hi\x1b[201~\n");

        fixture.finish();
    }

    struct Completion(Arc<AtomicBool>);

    impl Drop for Completion {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn the_wheel_sends_arrow_keys_to_a_program_on_the_alternate_screen() {
        let fixture = Fixture::new();
        fixture.command("stty echo echoctl; printf '\\033[?1049hALT%s\\n' 4378; cat");
        fixture.wait_text("ALT4378");
        fixture.session.scroll(crate::keys::ScrollBy::Lines(1)).unwrap();
        fixture.wait_text("^[[A");
        fixture.session.scroll(crate::keys::ScrollBy::Lines(-1)).unwrap();
        fixture.wait_text("^[[B");
    }

    #[test]
    fn close_signals_the_foreground_job_and_reaps_the_shell() {
        let fixture = Fixture::new();
        let job_directory = fixture.directory.path().join("job");
        std::fs::create_dir(&job_directory).unwrap();
        fixture.command("trap ':' HUP; set -m; /bin/sh -c 'cd job || exit 127; trap \"printf received > ../job-hup; exit 0\" HUP; printf \"JOB_READY4378\\n\"; while :; do :; done'");
        fixture.wait_text("JOB_READY4378");
        let controller = fixture.session.shared.controller.lock().clone().unwrap();
        let group = crate::foreground::foreground_group(controller.as_fd()).unwrap().unwrap();
        assert_ne!(group, process_of(&fixture.session));
        let program = fixture.session.running_program().unwrap();
        assert!(matches!(program.as_deref(), Some("sh" | "bash" | "dash")), "{program:?}");
        assert_eq!(
            fixture.session.working_directory().unwrap(),
            fixture.directory.path().canonicalize().unwrap()
        );
        fixture.finish();
        assert_eq!(
            std::fs::read_to_string(fixture.directory.path().join("job-hup")).unwrap(),
            "received"
        );
    }

    #[test]
    fn ended_shell_keeps_scrollback_selection_search_and_snapshot() {
        let fixture = Fixture::new();
        fixture.command(
            "i=0; while [ $i -lt 100 ]; do printf 'saved4378\\n'; i=$((i+1)); done; exit 7",
        );
        let began = Instant::now();
        while !fixture.session.shared.child.lock().reaped {
            assert!(began.elapsed() < DEADLINE);
            std::thread::sleep(Duration::from_millis(5));
        }
        let session = &fixture.session;
        session.scroll(crate::keys::ScrollBy::Top).unwrap();
        let mut snapshot = ScreenSnapshot::default();
        session.snapshot(&mut snapshot);
        assert!(snapshot.display_offset > 0);
        let hit = session
            .find("saved4378", crate::screen::FindDirection::Forward, None)
            .unwrap()
            .unwrap();
        session
            .select(crate::keys::SelectionChange::Start {
                kind: crate::keys::SelectionKind::Simple,
                column: hit.start_column,
                row: hit.line,
            })
            .unwrap();
        session
            .select(crate::keys::SelectionChange::Extend {
                column: hit.end_column - 1,
                row: hit.line,
            })
            .unwrap();
        assert_eq!(session.selected_text().as_deref(), Some("saved4378"));
        session.snapshot(&mut snapshot);
        assert_eq!(
            snapshot.cells.len(),
            usize::from(snapshot.columns) * usize::from(snapshot.rows)
        );
        session.scroll(crate::keys::ScrollBy::Bottom).unwrap();
        session.snapshot(&mut snapshot);
        assert_eq!(snapshot.display_offset, 0);
        session.resize(crate::session::GridSize { columns: 80, ..crate::size() }).unwrap();
        session.snapshot(&mut snapshot);
        assert_eq!(snapshot.columns, 80);
        assert!(session.running_program().unwrap().is_none());
        assert!(matches!(
            session.send_text("x", true),
            Err(shared_errors::Error::Terminal { reason: shared_errors::TerminalError::Ended })
        ));
    }

    #[test]
    fn held_sync_update_releases_through_session_notification_without_more_output() {
        let fixture = Fixture::new();
        fixture.session.change();
        let mut notified = std::pin::pin!(fixture.session.changed());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        while std::future::Future::poll(notified.as_mut(), &mut context).is_ready() {
            notified.set(fixture.session.changed());
        }
        fixture.command("printf '\\033[?2026hSYNC_HELD4378'");
        let began = Instant::now();
        loop {
            if std::future::Future::poll(notified.as_mut(), &mut context).is_ready() {
                let released = fixture.session.shared.screen.lock().sync_wait().is_none();
                if released
                    && fixture.text().contains("SYNC_HELD4378")
                    && fixture.session.change().screen_updated
                {
                    break;
                }
                notified.set(fixture.session.changed());
            }
            assert!(began.elapsed() < DEADLINE);
            std::thread::sleep(Duration::from_millis(1));
        }
        fixture.finish();
    }

    #[test]
    fn search_continues_wraps_and_finishes_while_output_arrives() {
        let fixture = Fixture::new();
        super::feed(
            &fixture.session.shared,
            b"history\r\n".repeat(crate::limits::SCROLLBACK_LINES).as_slice(),
        );
        super::feed(&fixture.session.shared, b"\x1b[1;1Hneedle4378 needle4378\r\n");
        let shared = Arc::clone(&fixture.session.shared);
        let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&writes);
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Completion(Arc::clone(&stop));
        let worker = std::thread::spawn(move || {
            let began = Instant::now();
            while !stop.load(Ordering::Acquire)
                && began.elapsed() < DEADLINE
                && count.load(Ordering::Acquire) < crate::limits::SCROLLBACK_LINES / 4
            {
                super::feed(&shared, b"ongoing\r\n");
                count.fetch_add(1, Ordering::Release);
                std::thread::yield_now();
            }
        });
        while writes.load(Ordering::Acquire) == 0 {
            std::thread::yield_now();
        }
        let session = &fixture.session;
        use crate::screen::FindDirection::{Backward, Forward};
        let place = |hit: crate::screen::FindHit| {
            (i64::from(hit.line) + hit.generation as i64, hit.start_column)
        };
        let began = Instant::now();
        for _ in 0..10 {
            let first = session.find("needle4378", Forward, None).unwrap().unwrap();
            let second = session.find("needle4378", Forward, Some(first)).unwrap().unwrap();
            assert_eq!(place(first).0, place(second).0);
            assert!(first.start_column < second.start_column);
            for (direction, from, expected) in [
                (Forward, Some(second), first),
                (Backward, None, second),
                (Backward, Some(second), first),
                (Backward, Some(first), second),
            ] {
                let hit = session.find("needle4378", direction, from).unwrap().unwrap();
                assert_eq!(place(hit), place(expected));
            }
            assert!(session.find("absent4378", Forward, None).unwrap().is_none());
        }
        assert!(began.elapsed() < DEADLINE);
        assert!(writes.load(Ordering::Acquire) > 1);
        assert!(matches!(
            session.find("", Forward, None),
            Err(shared_errors::Error::Terminal {
                reason: shared_errors::TerminalError::InvalidSearch
            })
        ));
        assert!(matches!(
            session.find(&"é".repeat(crate::limits::MAX_SEARCH_QUERY_CHARS + 1), Forward, None),
            Err(shared_errors::Error::Terminal {
                reason: shared_errors::TerminalError::InvalidSearch
            })
        ));
        assert!(
            session
                .find(&"é".repeat(crate::limits::MAX_SEARCH_QUERY_CHARS), Forward, None)
                .unwrap()
                .is_none()
        );
        drop(finished);
        worker.join().unwrap();
        fixture.finish();
    }

    #[test]
    fn search_hit_shifts_by_real_growth_across_a_scrollback_trim() {
        let fixture = Fixture::new();
        use crate::screen::FindDirection::Forward;
        super::feed(
            &fixture.session.shared,
            b"filler4378\r\n".repeat(crate::limits::SCROLLBACK_LINES).as_slice(),
        );
        super::feed(&fixture.session.shared, b"needle4378 needle4378\r\n");
        let session = &fixture.session;
        let before = session.find("needle4378", Forward, None).unwrap().unwrap();
        let post_needle_filler = crate::limits::SCROLLBACK_SLACK;
        super::feed(
            &fixture.session.shared,
            b"filler4378\r\n".repeat(post_needle_filler).as_slice(),
        );
        let second = session
            .find("needle4378", Forward, Some(before))
            .unwrap()
            .expect("a trim only drops lines older than the needle's line");
        assert_eq!(second.line, before.line - post_needle_filler as i32);
        assert!(second.start_column > before.start_column);
        let wrapped = session.find("needle4378", Forward, Some(second)).unwrap().unwrap();
        assert_eq!(wrapped.line, second.line);
        assert!(wrapped.start_column < second.start_column);
        fixture.finish();
    }

    #[test]
    fn search_summary_position_stays_right_across_a_scrollback_trim() {
        let fixture = Fixture::new();
        use crate::screen::FindDirection::Forward;
        super::feed(
            &fixture.session.shared,
            b"filler4378\r\n".repeat(crate::limits::SCROLLBACK_LINES).as_slice(),
        );
        super::feed(&fixture.session.shared, b"needle4378\r\n");
        let session = &fixture.session;
        let before = session.find("needle4378", Forward, None).unwrap().unwrap();
        assert_eq!(session.search_summary("needle4378", Some(before)).unwrap(), (Some(0), 1));
        let post_needle_filler = crate::limits::SCROLLBACK_SLACK;
        super::feed(
            &fixture.session.shared,
            b"filler4378\r\nneedle4378\r\n".repeat(post_needle_filler).as_slice(),
        );
        let (position, total) = session.search_summary("needle4378", Some(before)).unwrap();
        assert_eq!(position, Some(0));
        assert_eq!(total, 1 + post_needle_filler);
        fixture.finish();
    }

    #[test]
    fn links_in_line_reflect_content_overwritten_between_hover_and_click() {
        let fixture = Fixture::new();
        super::feed(&fixture.session.shared, b"\x1b[1;1Hhttps://example.test/first\r\n");
        let session = &fixture.session;
        let hovered = session.links_in_line(0);
        assert_eq!(hovered.len(), 1);
        assert!(matches!(
            &hovered[0].kind,
            crate::links::TerminalLinkKind::WebAddress(url)
                if url == "https://example.test/first"
        ));
        super::feed(&fixture.session.shared, b"\x1b[1;1Hno link on this row now        \r\n");
        let clicked = session.links_in_line(0);
        assert!(clicked.is_empty());
        assert_ne!(hovered, clicked);
        fixture.finish();
    }

    const OUTPUT_BYTES: usize = 2_000_000;
    const SEQUENCE_BYTES: usize = 4 * 1024;

    #[test]
    fn output_with_snapshots_completes_under_a_generous_stall_bound() {
        let fixture = Fixture::new();
        let shared = Arc::clone(&fixture.session.shared);
        let done = Arc::new(AtomicBool::new(false));
        let finished = Arc::clone(&done);
        let worker = std::thread::spawn(move || {
            let _completion = Completion(finished);
            let block = b"line 0123456789\r\n".repeat(2048);
            let mut bytes = 0;
            let began = Instant::now();
            while bytes < OUTPUT_BYTES {
                super::feed(&shared, &block);
                bytes += block.len();
                assert!(began.elapsed() < Duration::from_secs(120));
            }
            shared.screen.lock().resize(crate::session::GridSize {
                columns: 500,
                rows: 300,
                ..crate::size()
            });
            for sequence in [b"\x1b[2J".as_slice(), b"\x1b#8", b"a\x1b[500b", b"\x1b[?2026h"] {
                let began = Instant::now();
                let mut processed = 0;
                while processed < SEQUENCE_BYTES {
                    super::feed(&shared, sequence);
                    processed += sequence.len();
                    assert!(began.elapsed() < Duration::from_secs(120));
                }
                assert!(processed >= SEQUENCE_BYTES);
            }
            super::feed(&shared, b"\r\nCOMPLETE4378");
            bytes
        });
        let mut snapshot = ScreenSnapshot::default();
        let mut population = 0;
        let mut longest = Duration::ZERO;
        while !done.load(Ordering::Acquire) {
            let began = Instant::now();
            fixture.session.snapshot(&mut snapshot);
            longest = longest.max(began.elapsed());
            assert!(
                fixture
                    .session
                    .find("NO_MATCH4378", crate::screen::FindDirection::Forward, None)
                    .unwrap()
                    .is_none()
            );
            population += 1;
            std::thread::sleep(Duration::from_micros(200));
        }
        assert!(worker.join().unwrap() >= OUTPUT_BYTES);
        assert!(population > 0);
        assert!(longest < Duration::from_secs(5));
        assert!(fixture.text().contains("COMPLETE4378"));
    }
    #[test]
    fn cat_round_trip_and_change_notification_have_a_generous_stall_bound() {
        let fixture = Fixture::new();
        fixture.command("command -v cat >/dev/null || { printf 'MISSING_CAT4378\\n'; exit 127; }; stty -echo || exit 127; printf 'CAT_READY4378\\n'; cat");
        fixture.wait_text("CAT_READY4378");
        let mut elapsed = Vec::new();
        for index in 0..20 {
            let marker = format!("echo4378-{index:02}");
            let began = Instant::now();
            fixture.session.paste_confirmed(&format!("{marker}\n")).unwrap();
            fixture.wait_text(&marker);
            elapsed.push(began.elapsed());
        }
        assert_eq!(elapsed.len(), 20);
        elapsed.sort();
        assert!(elapsed[18] < Duration::from_millis(250));
        let mut notified = std::pin::pin!(fixture.session.changed());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(std::future::Future::poll(notified.as_mut(), &mut context).is_ready());
        fixture.finish();
        let closing = fixture.session.close();
        let mut wait = std::pin::pin!(closing.wait());
        assert!(std::future::Future::poll(wait.as_mut(), &mut context).is_ready());
    }
}

mod crash_checks {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    struct Owner(std::process::Child);

    impl Drop for Owner {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "subprocess helper"]
    fn crash_owner_entry() {
        let directory =
            std::env::var("TERMINAL_CRASH_DIRECTORY").expect("crash helper requires its directory");
        let directory = std::path::PathBuf::from(directory);
        let session = super::Session::spawn_resolved(
            super::SpawnRequest {
                directory: directory.clone(),
                size: crate::size(),
                descriptor_limit: Some(64),
                environment: vec![
                    ("PATH".into(), std::env::var_os("PATH").expect("test process needs PATH")),
                    ("HOME".into(), directory.join("no-home").to_str().unwrap().into()),
                    ("PS1".into(), std::ffi::OsString::new()),
                ],
                shell: None,
                agent_folder: Default::default(),
            },
            crate::shell::ResolvedShell { executable: "/bin/sh".into(), arg0: "sh".into() },
        )
        .unwrap();
        std::fs::write(
            directory.join("shell-pid.pending"),
            super::process_of(&session).as_raw_pid().to_string(),
        )
        .unwrap();
        std::fs::rename(directory.join("shell-pid.pending"), directory.join("shell-pid")).unwrap();
        loop {
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn killing_the_owner_closes_the_controlling_terminal() {
        let directory = tempfile::Builder::new().prefix("terminal-crash-").tempdir().unwrap();
        let mut owner = Owner(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "session::crash_checks::crash_owner_entry",
                    "--ignored",
                    "--nocapture",
                ])
                .env_clear()
                .env("PATH", std::env::var_os("PATH").expect("test process needs PATH"))
                .env("TERMINAL_CRASH_DIRECTORY", directory.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let began = Instant::now();
        let pid_file = directory.path().join("shell-pid");
        while !pid_file.exists() {
            assert!(began.elapsed() < Duration::from_secs(10));
            assert!(owner.0.try_wait().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid: libc::pid_t = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
        owner.0.kill().unwrap();
        owner.0.wait().unwrap();
        let began = Instant::now();
        loop {
            if unsafe { libc::kill(pid, 0) } < 0 {
                assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
                break;
            }
            #[cfg(target_os = "linux")]
            {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
                if let Ok(stat) = stat
                    && stat.rsplit_once(") ").is_some_and(|(_, fields)| fields.starts_with('Z'))
                {
                    break;
                }
            }
            assert!(began.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

mod channel_session {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use parking_lot::Mutex;
    use shared_errors::{Error, TerminalError};

    use super::{GridSize, Session, SessionEndReason};
    use crate::channel::{ChannelEvent, ChannelInput, ChannelOutput};
    use crate::snapshot::ScreenSnapshot;

    const DEADLINE: Duration = Duration::from_secs(10);

    struct Guest(mpsc::Receiver<ChannelEvent>);

    impl ChannelOutput for Guest {
        fn next_event(&mut self) -> Result<ChannelEvent, Error> {
            self.0.recv().map_err(|_| Error::Terminal { reason: TerminalError::Ended })
        }
    }

    #[derive(Default)]
    struct Heard {
        keys: Vec<u8>,
        sizes: Vec<GridSize>,
        closed: bool,
    }

    struct Keys {
        heard: Arc<Mutex<Heard>>,
        guest: Mutex<Option<mpsc::Sender<ChannelEvent>>>,
    }

    impl ChannelInput for Keys {
        fn send(&self, bytes: &[u8]) -> Result<(), Error> {
            self.heard.lock().keys.extend_from_slice(bytes);
            Ok(())
        }

        fn resize(&self, size: GridSize) -> Result<(), Error> {
            self.heard.lock().sizes.push(size);
            Ok(())
        }

        fn close(&self) -> Result<(), Error> {
            self.heard.lock().closed = true;
            self.guest.lock().take();
            Ok(())
        }
    }

    fn until(done: impl Fn() -> bool) {
        let began = Instant::now();
        while !done() {
            assert!(began.elapsed() < DEADLINE, "the channel terminal did not get there");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn attach() -> (Session, mpsc::Sender<ChannelEvent>, Arc<Mutex<Heard>>) {
        let (guest, events) = mpsc::channel();
        let heard = Arc::new(Mutex::new(Heard::default()));
        let keys = Keys { heard: Arc::clone(&heard), guest: Mutex::new(Some(guest.clone())) };
        let session = Session::attach(
            crate::size(),
            PathBuf::from("/worktree"),
            Box::new(Guest(events)),
            Arc::new(keys),
        )
        .unwrap();
        (session, guest, heard)
    }

    fn text(session: &Session) -> String {
        let mut snapshot = ScreenSnapshot::default();
        session.snapshot(&mut snapshot);
        snapshot.cells.iter().map(|cell| cell.glyph).collect()
    }

    #[test]
    fn output_input_and_size_cross_the_channel_and_the_exit_ends_the_session() {
        let (session, guest, heard) = attach();
        assert!(session.runs_in_channel());
        guest.send(ChannelEvent::Output(b"guest-ready".to_vec())).unwrap();
        until(|| text(&session).contains("guest-ready"));
        session.send_text("ls", false).unwrap();
        until(|| heard.lock().keys == b"ls");
        let wider = GridSize { columns: 120, ..crate::size() };
        session.resize(wider).unwrap();
        until(|| heard.lock().sizes.last() == Some(&wider));
        assert_eq!(session.running_program().unwrap(), None);
        assert_eq!(session.working_directory().unwrap(), PathBuf::from("/worktree"));
        guest.send(ChannelEvent::Exited { code: 3 }).unwrap();
        until(|| session.is_reaped());
        assert_eq!(session.change().ended, Some(SessionEndReason::Exited { code: 3 }));
        assert!(session.send_text("late", false).is_err());
    }

    #[test]
    fn the_end_of_the_run_is_told_apart_from_an_exit() {
        let (session, guest, _heard) = attach();
        guest.send(ChannelEvent::RunEnded).unwrap();
        until(|| session.is_reaped());
        assert_eq!(session.change().ended, Some(SessionEndReason::RunEnded));
    }

    #[derive(Default)]
    struct Stuck {
        writer: Mutex<()>,
        sending: AtomicBool,
        closed: AtomicBool,
    }

    impl ChannelInput for Stuck {
        fn send(&self, _bytes: &[u8]) -> Result<(), Error> {
            let _writer = self.writer.lock();
            self.sending.store(true, Ordering::Release);
            until(|| self.closed.load(Ordering::Acquire));
            Err(Error::Terminal { reason: TerminalError::Ended })
        }

        fn resize(&self, _size: GridSize) -> Result<(), Error> {
            let _writer = self.writer.lock();
            Ok(())
        }

        fn close(&self) -> Result<(), Error> {
            self.closed.store(true, Ordering::Release);
            Ok(())
        }
    }

    #[test]
    fn a_blocked_paste_holds_up_neither_the_screen_nor_closing() {
        let (guest, events) = mpsc::channel();
        let stuck = Arc::new(Stuck::default());
        let session = Session::attach(
            crate::size(),
            PathBuf::from("/worktree"),
            Box::new(Guest(events)),
            Arc::clone(&stuck) as Arc<dyn ChannelInput>,
        )
        .unwrap();
        session.send_text("paste", false).unwrap();
        until(|| stuck.sending.load(Ordering::Acquire));
        session.resize(GridSize { columns: 120, ..crate::size() }).unwrap();
        guest.send(ChannelEvent::Output(b"still-drawing".to_vec())).unwrap();
        until(|| text(&session).contains("still-drawing"));
        let closing = session.close();
        assert!(stuck.closed.load(Ordering::Acquire));
        drop(guest);
        until(|| closing.is_finished());
    }

    #[test]
    fn closing_the_tab_closes_the_channel_without_a_process_to_wait_for() {
        let (session, guest, heard) = attach();
        drop(guest);
        let closing = session.close();
        until(|| closing.is_finished());
        assert!(heard.lock().closed);
    }
}
