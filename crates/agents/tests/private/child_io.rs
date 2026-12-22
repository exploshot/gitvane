use super::*;

#[test]
fn native_exit_descriptors_close_on_exec() {
    use std::process::{Command, Stdio};

    let mut child =
        Command::new("sh").args(["-c", "read release"]).stdin(Stdio::piped()).spawn().unwrap();
    let wait = ChildIoWait::new(&child);
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    let wait = wait.unwrap();
    let flags = wait.exit.as_ref().map(rustix::io::fcntl_getfd).transpose().unwrap();
    wait.wait(&[], &[], Duration::from_secs(i32::MAX as u64)).unwrap();
    if let Some(flags) = flags {
        assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
    }
}
