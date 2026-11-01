use shared_errors::{AgentRunError, Error, Result};
use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "linux")]
#[path = "os_sandbox_linux.rs"]
mod linux;

#[cfg(target_os = "macos")]
const SANDBOX_PROGRAM: &str = "/usr/bin/sandbox-exec";
#[cfg(target_os = "linux")]
const SANDBOX_PROGRAM: &str = "/usr/bin/bwrap";
#[cfg(target_os = "macos")]
const MACOS_READ_ROOTS: &[&str] =
    &["/System", "/Library", "/usr", "/bin", "/sbin", "/dev", "/private/etc", "/nix/store"];
#[cfg(target_os = "linux")]
const LINUX_READ_ROOTS: &[&str] = &["/usr", "/bin", "/lib", "/lib64", "/etc", "/nix/store"];
#[cfg(target_os = "linux")]
const SANDBOX_WORKTREE: &str = "/worktree";
#[cfg(target_os = "linux")]
const SANDBOX_HOME: &str = "/worktree";

pub fn unavailable() -> Error {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: "OsSandbox".to_owned(),
            micro_vm_refusal: None,
        },
    }
}

pub fn available() -> bool {
    #[cfg(target_os = "linux")]
    if linux::available() {
        return true;
    }
    std::fs::metadata(SANDBOX_PROGRAM).is_ok_and(|metadata| metadata.is_file())
}

pub fn command(worktree: &Path, executable: &Path, arguments: &[OsString]) -> Result<Command> {
    let canonical = std::fs::canonicalize(worktree).map_err(|_| unavailable())?;
    if canonical != worktree || !canonical.is_dir() || !executable.is_absolute() {
        return Err(unavailable());
    }
    #[cfg(target_os = "linux")]
    if linux::available() {
        let policy = linux::Policy::new(worktree, executable)?;
        let mut command = Command::new(executable);
        command.args(arguments).env("HOME", worktree).env("TMPDIR", worktree);
        unsafe {
            command.pre_exec(move || policy.apply());
        }
        return Ok(command);
    }
    let (program, arguments) = launcher(worktree, executable, arguments)?;
    let mut command = Command::new(program);
    command.args(arguments);
    #[cfg(target_os = "macos")]
    command.env("HOME", worktree).env("TMPDIR", worktree);
    Ok(command)
}

fn launcher(
    worktree: &Path,
    executable: &Path,
    arguments: &[OsString],
) -> Result<(PathBuf, Vec<OsString>)> {
    if !available() || !worktree.is_absolute() || !executable.is_absolute() {
        return Err(unavailable());
    }
    #[cfg(target_os = "macos")]
    {
        let worktree = worktree.to_str().ok_or_else(unavailable)?;
        let executable_text = executable.to_str().ok_or_else(unavailable)?;
        let home = std::env::var_os("HOME").ok_or_else(unavailable)?;
        let ssh = Path::new(&home).join(".ssh");
        let ssh = ssh.to_str().ok_or_else(unavailable)?;
        if [worktree, executable_text, ssh].iter().any(|path| path.chars().any(char::is_control)) {
            return Err(unavailable());
        }
        let mut profile = String::from(
            "(version 1)(deny default)(deny network*)(allow process-exec)(allow process-fork)",
        );
        profile.push_str("(allow file-read* ");
        for root in MACOS_READ_ROOTS {
            profile.push_str(&format!("(subpath \"{}\")", scheme_string(root)));
        }
        profile.push_str(&format!("(subpath \"{}\")", scheme_string(worktree)));
        profile.push_str(&format!("(literal \"{}\")", scheme_string(executable_text)));
        profile.push(')');
        profile.push_str(&format!("(deny file-read* (subpath \"{}\"))", scheme_string(ssh)));
        profile.push_str(&format!("(allow file-write* (subpath \"{}\"))", scheme_string(worktree)));
        let mut wrapped =
            vec![OsString::from("-p"), OsString::from(profile), executable.as_os_str().to_owned()];
        wrapped.extend_from_slice(arguments);
        Ok((PathBuf::from(SANDBOX_PROGRAM), wrapped))
    }
    #[cfg(target_os = "linux")]
    {
        let mut wrapped: Vec<OsString> = vec![
            "--die-with-parent".into(),
            "--unshare-all".into(),
            "--proc".into(),
            "/proc".into(),
            "--dev".into(),
            "/dev".into(),
            "--symlink".into(),
            SANDBOX_WORKTREE.into(),
            "/tmp".into(),
            "--dir".into(),
            SANDBOX_WORKTREE.into(),
        ];
        for root in LINUX_READ_ROOTS {
            wrapped.extend([
                OsString::from("--ro-bind-try"),
                OsString::from(root),
                OsString::from(root),
            ]);
        }
        wrapped.extend([
            "--ro-bind".into(),
            executable.as_os_str().to_owned(),
            "/runner".into(),
            "--bind".into(),
            worktree.as_os_str().to_owned(),
            SANDBOX_WORKTREE.into(),
            "--chdir".into(),
            SANDBOX_WORKTREE.into(),
            "--setenv".into(),
            "HOME".into(),
            SANDBOX_HOME.into(),
            "--setenv".into(),
            "TMPDIR".into(),
            SANDBOX_WORKTREE.into(),
            "--".into(),
            "/runner".into(),
        ]);
        wrapped.extend_from_slice(arguments);
        Ok((PathBuf::from(SANDBOX_PROGRAM), wrapped))
    }
}

#[cfg(target_os = "macos")]
fn scheme_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn probe(worktree: &Path) -> Result<()> {
    let executable = Path::new("/usr/bin/true");
    let status = command(worktree, executable, &[])?.status().map_err(|_| unavailable())?;
    if status.success() { Ok(()) } else { Err(unavailable()) }
}
