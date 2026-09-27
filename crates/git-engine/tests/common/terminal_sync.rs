use std::fs::File;
#[cfg(target_os = "linux")]
use std::io::Read;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(target_os = "linux")]
const EVENT_BUFFER_BYTES: usize = 4096;

fn poll_event(fd: libc::c_int, deadline: Instant) {
    loop {
        let remaining = deadline.checked_duration_since(Instant::now()).expect("event timeout");
        let milliseconds = remaining.as_millis().max(1).try_into().unwrap();
        let mut event = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let result = unsafe { libc::poll(&mut event, 1, milliseconds) };
        if result == -1 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        assert!(result > 0, "event wait failed: {}", io::Error::last_os_error());
        assert_eq!(event.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL), 0);
        assert_ne!(event.revents & libc::POLLIN, 0);
        return;
    }
}

#[cfg(target_os = "linux")]
fn watch_directory(directory: &Path) -> File {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    assert_ne!(fd, -1);
    let watch = unsafe { File::from_raw_fd(fd) };
    let path = CString::new(directory.as_os_str().as_bytes()).unwrap();
    let mask = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE;
    assert_ne!(unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) }, -1);
    watch
}

#[cfg(target_os = "macos")]
fn watch_directory(directory: &Path) -> (File, File) {
    let directory = File::open(directory).unwrap();
    let fd = unsafe { libc::kqueue() };
    assert_ne!(fd, -1);
    let queue = unsafe { File::from_raw_fd(fd) };
    assert_ne!(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }, -1);
    let event = libc::kevent {
        ident: directory.as_raw_fd() as libc::uintptr_t,
        filter: libc::EVFILT_VNODE,
        flags: libc::EV_ADD | libc::EV_CLEAR,
        fflags: libc::NOTE_WRITE,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    assert_ne!(
        unsafe { libc::kevent(fd, &event, 1, std::ptr::null_mut(), 0, std::ptr::null()) },
        -1
    );
    (queue, directory)
}

pub fn wait_for_file(path: &Path) {
    wait_for_file_until(path, Instant::now() + TIMEOUT);
}

pub fn wait_for_file_until(path: &Path, deadline: Instant) {
    let directory = path.parent().unwrap();
    #[cfg(target_os = "linux")]
    let mut watch = watch_directory(directory);
    #[cfg(target_os = "macos")]
    let (watch, _directory) = watch_directory(directory);
    loop {
        match path.try_exists() {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => panic!("cannot inspect {}: {error}", path.display()),
        }
        poll_event(watch.as_raw_fd(), deadline);
        #[cfg(target_os = "linux")]
        {
            let mut events = [0_u8; EVENT_BUFFER_BYTES];
            loop {
                match watch.read(&mut events) {
                    Ok(bytes) => {
                        assert!(bytes > 0);
                        break;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => panic!("cannot read file events: {error}"),
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let mut event = unsafe { std::mem::zeroed::<libc::kevent>() };
            let timeout = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            loop {
                let result = unsafe {
                    libc::kevent(watch.as_raw_fd(), std::ptr::null(), 0, &mut event, 1, &timeout)
                };
                if result == -1 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                assert_eq!(result, 1);
                assert_eq!(event.flags & libc::EV_ERROR, 0);
                break;
            }
        }
    }
}

pub fn publish(path: &Path, bytes: impl AsRef<[u8]>) {
    let mut pending = tempfile::NamedTempFile::new_in(path.parent().unwrap()).unwrap();
    pending.write_all(bytes.as_ref()).unwrap();
    pending.persist(path).unwrap();
}

pub fn wait_child(child: Child) -> ExitStatus {
    wait_child_until(child, Instant::now() + TIMEOUT)
}

pub fn wait_child_until(mut child: Child, deadline: Instant) -> ExitStatus {
    let pid = child.id() as libc::pid_t;
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result = loop {
            match child.wait() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result,
            }
        };
        let _ = sender.send(result);
    });
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => result.unwrap(),
        Err(error) => {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("child {pid} wait failed: {error}");
        }
    }
}

pub fn wait_stopped(pid: i32, signal: i32, consume: bool) {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let options = libc::WSTOPPED | libc::WEXITED | libc::WNOWAIT;
        let result = loop {
            let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
            let result =
                unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) };
            if result == 0 {
                if info.si_code != libc::CLD_STOPPED {
                    break Err(io::Error::other(format!(
                        "child {pid} exited before stop: code {}, status {}",
                        info.si_code,
                        unsafe { info.si_status() }
                    )));
                }
                if consume {
                    loop {
                        let consumed = unsafe {
                            libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WSTOPPED)
                        };
                        if consumed == 0 {
                            break;
                        }
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::Interrupted {
                            let _ = sender.send(Err(error));
                            return;
                        }
                    }
                }
                break Ok(unsafe { info.si_status() });
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                break Err(error);
            }
        };
        let _ = sender.send(result);
    });
    match receiver.recv_timeout(TIMEOUT) {
        Ok(result) => assert_eq!(result.unwrap(), signal, "unexpected child stop"),
        Err(error) => {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("child {pid} stop wait failed: {error}");
        }
    }
}
