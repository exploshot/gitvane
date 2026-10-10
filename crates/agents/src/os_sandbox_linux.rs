use super::{LINUX_READ_ROOTS, unavailable};
use shared_errors::Result;
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
const MIN_LANDLOCK_ABI: libc::c_long = 3;
const ACCESS_EXECUTE: u64 = 1 << 0;
const ACCESS_WRITE_FILE: u64 = 1 << 1;
const ACCESS_READ_FILE: u64 = 1 << 2;
const ACCESS_READ_DIR: u64 = 1 << 3;
const ACCESS_REMOVE_DIR: u64 = 1 << 4;
const ACCESS_REMOVE_FILE: u64 = 1 << 5;
const ACCESS_MAKE_CHAR: u64 = 1 << 6;
const ACCESS_MAKE_DIR: u64 = 1 << 7;
const ACCESS_MAKE_REG: u64 = 1 << 8;
const ACCESS_MAKE_SOCK: u64 = 1 << 9;
const ACCESS_MAKE_FIFO: u64 = 1 << 10;
const ACCESS_MAKE_BLOCK: u64 = 1 << 11;
const ACCESS_MAKE_SYM: u64 = 1 << 12;
const ACCESS_REFER: u64 = 1 << 13;
const ACCESS_TRUNCATE: u64 = 1 << 14;
const READ_ACCESS: u64 = ACCESS_EXECUTE | ACCESS_READ_FILE | ACCESS_READ_DIR;
const WRITE_ACCESS: u64 = ACCESS_WRITE_FILE
    | ACCESS_REMOVE_DIR
    | ACCESS_REMOVE_FILE
    | ACCESS_MAKE_CHAR
    | ACCESS_MAKE_DIR
    | ACCESS_MAKE_REG
    | ACCESS_MAKE_SOCK
    | ACCESS_MAKE_FIFO
    | ACCESS_MAKE_BLOCK
    | ACCESS_MAKE_SYM
    | ACCESS_REFER
    | ACCESS_TRUNCATE;
const HANDLED_ACCESS: u64 = READ_ACCESS | WRITE_ACCESS;
const BPF_LOAD_ABSOLUTE: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
const BPF_JUMP_EQUAL: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
const BPF_JUMP_SET: u16 = (libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K) as u16;
const BPF_RETURN: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
const SECCOMP_NR_OFFSET: u32 = 0;
const SECCOMP_ARCH_OFFSET: u32 = 4;
const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;
#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xc000_00b7;
#[cfg(target_arch = "aarch64")]
const SYS_FCHMODAT2: u32 = 452;
#[cfg(target_arch = "x86_64")]
const SYS_FCHMODAT2: u32 = libc::SYS_fchmodat2 as u32;

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
}

#[repr(C)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

pub struct Policy {
    ruleset: File,
    filters: Vec<libc::sock_filter>,
}

pub fn available() -> bool {
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<RulesetAttr>(),
            0,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    abi >= MIN_LANDLOCK_ABI
}

impl Policy {
    pub fn new(worktree: &Path, executable: &Path) -> Result<Self> {
        if !available() || !worktree.is_absolute() || !executable.is_absolute() {
            return Err(unavailable());
        }
        let canonical = std::fs::canonicalize(worktree).map_err(|_| unavailable())?;
        if canonical != worktree || !canonical.is_dir() {
            return Err(unavailable());
        }
        let attr = RulesetAttr { handled_access_fs: HANDLED_ACCESS };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr,
                std::mem::size_of::<RulesetAttr>(),
                0,
            )
        };
        if fd < 0 {
            return Err(unavailable());
        }
        let ruleset = unsafe { File::from_raw_fd(fd as i32) };
        for path in LINUX_READ_ROOTS {
            add_rule(&ruleset, Path::new(path), READ_ACCESS, true)?;
        }
        add_rule(&ruleset, executable, ACCESS_EXECUTE | ACCESS_READ_FILE, false)?;
        add_rule(&ruleset, Path::new("/dev/null"), ACCESS_READ_FILE | ACCESS_WRITE_FILE, false)?;
        add_rule(&ruleset, worktree, HANDLED_ACCESS, false)?;
        Ok(Self { ruleset, filters: seccomp_filters() })
    }

    pub fn apply(&self) -> io::Result<()> {
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { libc::syscall(libc::SYS_landlock_restrict_self, self.ruleset.as_raw_fd(), 0) }
            != 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut program = libc::sock_fprog {
            len: u16::try_from(self.filters.len())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
            filter: self.filters.as_ptr() as *mut libc::sock_filter,
        };
        if unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &mut program) }
            != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn add_rule(ruleset: &File, path: &Path, access: u64, optional: bool) -> Result<()> {
    let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| unavailable())?;
    let fd = unsafe { libc::open(name.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        if optional && io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
            return Ok(());
        }
        return Err(unavailable());
    }
    let parent = unsafe { File::from_raw_fd(fd) };
    let attr = PathBeneathAttr { allowed_access: access, parent_fd: parent.as_raw_fd() };
    if unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
            LANDLOCK_RULE_PATH_BENEATH,
            &attr,
            0,
        )
    } != 0
    {
        return Err(unavailable());
    }
    Ok(())
}

fn instruction(code: u16, jt: u8, jf: u8, k: u32) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}

fn seccomp_filters() -> Vec<libc::sock_filter> {
    let denied = SECCOMP_RET_ERRNO | libc::EPERM as u32;
    let mut filters = vec![
        instruction(BPF_LOAD_ABSOLUTE, 0, 0, SECCOMP_ARCH_OFFSET),
        instruction(BPF_JUMP_EQUAL, 1, 0, AUDIT_ARCH),
        instruction(BPF_RETURN, 0, 0, SECCOMP_RET_KILL_PROCESS),
        instruction(BPF_LOAD_ABSOLUTE, 0, 0, SECCOMP_NR_OFFSET),
        instruction(BPF_JUMP_SET, 0, 1, X32_SYSCALL_BIT),
        instruction(BPF_RETURN, 0, 0, SECCOMP_RET_KILL_PROCESS),
    ];
    let blocked = [
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_sendto,
        libc::SYS_sendmsg,
        libc::SYS_sendmmsg,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        libc::SYS_fchmod,
        libc::SYS_fchmodat,
        libc::SYS_fchown,
        libc::SYS_fchownat,
        libc::SYS_utimensat,
        libc::SYS_setxattr,
        libc::SYS_lsetxattr,
        libc::SYS_fsetxattr,
        libc::SYS_removexattr,
        libc::SYS_lremovexattr,
        libc::SYS_fremovexattr,
        libc::SYS_ptrace,
        libc::SYS_pidfd_getfd,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_open_by_handle_at,
        libc::SYS_mount,
        libc::SYS_umount2,
    ];
    for syscall in blocked {
        filters.push(instruction(BPF_JUMP_EQUAL, 0, 1, syscall as u32));
        filters.push(instruction(BPF_RETURN, 0, 0, denied));
    }
    #[cfg(target_arch = "x86_64")]
    for syscall in [
        libc::SYS_chmod,
        libc::SYS_chown,
        libc::SYS_lchown,
        libc::SYS_utime,
        libc::SYS_utimes,
        libc::SYS_futimesat,
    ] {
        filters.push(instruction(BPF_JUMP_EQUAL, 0, 1, syscall as u32));
        filters.push(instruction(BPF_RETURN, 0, 0, denied));
    }
    filters.push(instruction(BPF_JUMP_EQUAL, 0, 1, SYS_FCHMODAT2));
    filters.push(instruction(BPF_RETURN, 0, 0, denied));
    filters.push(instruction(BPF_RETURN, 0, 0, SECCOMP_RET_ALLOW));
    filters
}
