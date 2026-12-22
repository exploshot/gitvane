use super::*;

#[test]
fn missing_process_descriptor_bounds_exit_probes() {
    let wait = ChildIoWait { exit: None, track_exit: true };
    let started = Instant::now();
    while started.elapsed() < PROCESS_CONTROL_INTERVAL {
        wait.wait(&[], &[], Duration::from_secs(3)).unwrap();
    }
    assert!(started.elapsed() >= PROCESS_CONTROL_INTERVAL);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn native_exit_descriptors_close_on_exec() {
    let mut child = std::process::Command::new("/bin/sleep").arg("2").spawn().unwrap();
    let wait = ChildIoWait::new(&child).unwrap();
    let flags = wait.exit.as_ref().map(rustix::io::fcntl_getfd).transpose().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    match flags {
        Some(flags) => assert!(flags.contains(rustix::io::FdFlags::CLOEXEC)),
        None => {
            let started = Instant::now();
            wait.wait(&[], &[], Duration::from_secs(3)).unwrap();
            assert!(started.elapsed() < Duration::from_secs(1));
        }
    }
}
