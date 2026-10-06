use crate::process::start_owned_auth_probe;
use crate::{
    DirectoryIdentity, LeaseError, LeaseResult, LeaseService, MIN_WORKER_OUTPUT_UPDATES,
    SystemLeaseClock, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
    WorktreeAuthority,
};
use rustix::fs::{Mode, OFlags, open, openat};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use shared_types::remote_workers::WorkerOutcome;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const CLAUDE_PROGRAM: &str = "claude";
const CODEX_PROGRAM: &str = "codex";
const CLAUDE_VENDOR_DIRECTORY: &str = ".local/share/claude/versions";
const NPM_GLOBAL_DIRECTORY: &str = "lib/node_modules";
const USER_NPM_GLOBAL_DIRECTORY: &str = ".npm-global/lib/node_modules";
const USER_LOCAL_NPM_DIRECTORY: &str = ".local/lib/node_modules";
const USR_LOCAL_DIRECTORY: &str = "/usr/local";
const HOMEBREW_DIRECTORY: &str = "/opt/homebrew";
const CLAUDE_PACKAGE: &str = "@anthropic-ai/claude-code";
const CODEX_PACKAGE: &str = "@openai/codex";
const CLAUDE_CONFIG_DIRECTORY: &str = "CLAUDE_CONFIG_DIR";
const CODEX_CONFIG_DIRECTORY: &str = "CODEX_HOME";
const HOME_VARIABLE: &str = "HOME";
const PATH_VARIABLE: &str = "PATH";
const SAFE_VENDOR_PATH: &str = "/usr/bin:/bin";
const XDG_CONFIG_DIRECTORY: &str = "XDG_CONFIG_HOME";
const DESCRIPTOR_DIRECTORY: &str = "/dev/fd";
const ROOT_DIRECTORY: &str = "/";
const AUTH_PROBE_RUNTIME: Duration = Duration::from_secs(2);
const AUTH_PROBE_TTL: Duration = Duration::from_secs(10);
const AUTH_PROBE_HEARTBEAT: Duration = Duration::from_millis(100);
const AUTH_PROBE_STOP_WINDOW: Duration = Duration::from_secs(1);
const AUTH_PROBE_CAPACITY: usize = 1;
const TRUSTED_WRITE_MASK: u32 = 0o022;
const EXECUTABLE_MASK: u32 = 0o111;
const ROOT_UID: u32 = 0;
const SUCCESS_EXIT_CODE: u8 = 0;
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const EXECUTABLE_FLAGS: OFlags = OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn program(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => CLAUDE_PROGRAM,
        AccountToolKind::Codex => CODEX_PROGRAM,
    }
}

fn profile_command(tool: AccountToolKind) -> (&'static str, &'static [&'static str]) {
    match tool {
        AccountToolKind::ClaudeCode => (CLAUDE_CONFIG_DIRECTORY, &["auth", "status"]),
        AccountToolKind::Codex => (CODEX_CONFIG_DIRECTORY, &["login", "status"]),
    }
}

fn normal_components(path: &Path) -> Result<Vec<&OsStr>> {
    if !path.is_absolute() {
        return Err(unavailable());
    }
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return Err(unavailable());
    }
    components
        .map(|component| match component {
            Component::Normal(name) => Ok(name),
            _ => Err(unavailable()),
        })
        .collect()
}

fn open_directory(path: &Path) -> Result<File> {
    let mut directory = File::from(
        open(Path::new(ROOT_DIRECTORY), DIRECTORY_FLAGS, Mode::empty())
            .map_err(|_| unavailable())?,
    );
    for name in normal_components(path)? {
        directory = File::from(
            openat(&directory, name, DIRECTORY_FLAGS, Mode::empty()).map_err(|_| unavailable())?,
        );
    }
    Ok(directory)
}

fn trusted(metadata: &Metadata) -> bool {
    let user = rustix::process::geteuid().as_raw();
    (metadata.uid() == ROOT_UID || metadata.uid() == user)
        && metadata.permissions().mode() & TRUSTED_WRITE_MASK == 0
}

fn trusted_executable(path: &Path) -> Result<File> {
    let mut directory = File::from(
        open(Path::new(ROOT_DIRECTORY), DIRECTORY_FLAGS, Mode::empty())
            .map_err(|_| unavailable())?,
    );
    if !trusted(&directory.metadata().map_err(|_| unavailable())?) {
        return Err(unavailable());
    }
    let mut components = normal_components(path)?.into_iter().peekable();
    while let Some(name) = components.next() {
        if components.peek().is_none() {
            let executable = File::from(
                openat(&directory, name, EXECUTABLE_FLAGS, Mode::empty())
                    .map_err(|_| unavailable())?,
            );
            let metadata = executable.metadata().map_err(|_| unavailable())?;
            if !metadata.is_file()
                || !trusted(&metadata)
                || metadata.permissions().mode() & EXECUTABLE_MASK == 0
            {
                return Err(unavailable());
            }
            return Ok(executable);
        }
        directory = File::from(
            openat(&directory, name, DIRECTORY_FLAGS, Mode::empty()).map_err(|_| unavailable())?,
        );
        if !trusted(&directory.metadata().map_err(|_| unavailable())?) {
            return Err(unavailable());
        }
    }
    Err(unavailable())
}

fn vendor_installation(tool: AccountToolKind, path: &Path) -> Result<()> {
    let home = std::env::var_os(HOME_VARIABLE).ok_or_else(unavailable)?;
    let home = fs::canonicalize(PathBuf::from(home)).map_err(|_| unavailable())?;
    let package = match tool {
        AccountToolKind::ClaudeCode => CLAUDE_PACKAGE,
        AccountToolKind::Codex => CODEX_PACKAGE,
    };
    let npm_directories = [
        home.join(USER_NPM_GLOBAL_DIRECTORY),
        home.join(USER_LOCAL_NPM_DIRECTORY),
        PathBuf::from(USR_LOCAL_DIRECTORY).join(NPM_GLOBAL_DIRECTORY),
        PathBuf::from(HOMEBREW_DIRECTORY).join(NPM_GLOBAL_DIRECTORY),
    ];
    let native_installation = match tool {
        AccountToolKind::ClaudeCode => {
            let directory = home.join(CLAUDE_VENDOR_DIRECTORY);
            path.starts_with(&directory)
                && path.parent().and_then(Path::parent) == Some(directory.as_path())
                && path.file_name() == Some(OsStr::new(CLAUDE_PROGRAM))
        }
        AccountToolKind::Codex => false,
    };
    let npm_installation =
        npm_directories.iter().any(|directory| path.starts_with(directory.join(package)));
    if native_installation || npm_installation { Ok(()) } else { Err(unavailable()) }
}

pub fn resolve_vendor_cli(tool: AccountToolKind) -> Result<PathBuf> {
    let search_path = std::env::var_os(PATH_VARIABLE).ok_or_else(unavailable)?;
    for directory in std::env::split_paths(&search_path) {
        if directory.as_os_str().is_empty() || !directory.is_absolute() {
            continue;
        }
        let candidate = directory.join(program(tool));
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(unavailable()),
        }
        let metadata = fs::metadata(&candidate).map_err(|_| unavailable())?;
        if !metadata.is_file() {
            continue;
        }
        let canonical = fs::canonicalize(&candidate).map_err(|_| unavailable())?;
        vendor_installation(tool, &canonical)?;
        trusted_executable(&canonical)?;
        return Ok(canonical);
    }
    Err(unavailable())
}

struct ProfileAuthority {
    path: PathBuf,
    directory: File,
    identity: DirectoryIdentity,
}

impl WorktreeAuthority for ProfileAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }

    fn common_repository_path(&self) -> &Path {
        &self.path
    }

    fn validate(&self) -> LeaseResult<()> {
        self.validate_directory(&self.directory)
    }

    fn validate_directory(&self, directory: &File) -> LeaseResult<()> {
        let metadata = directory.metadata().map_err(|_| LeaseError::AuthorityRefused)?;
        if !metadata.is_dir() || DirectoryIdentity::from_metadata(&metadata) != self.identity {
            return Err(LeaseError::AuthorityRefused);
        }
        Ok(())
    }

    fn inspected_directory(&self) -> Option<&File> {
        Some(&self.directory)
    }
}

fn pinned_profile(profile_root: &Path, profile: &Path) -> Result<File> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    open_directory(profile)
}

pub async fn vendor_auth_probe(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    executable: &Path,
) -> Result<bool> {
    let canonical_executable = fs::canonicalize(executable).map_err(|_| unavailable())?;
    if canonical_executable != executable {
        return Err(unavailable());
    }
    let executable = trusted_executable(executable)?;
    let directory = pinned_profile(profile_root, profile)?;
    let identity =
        DirectoryIdentity::from_metadata(&directory.metadata().map_err(|_| unavailable())?);
    let inherited_directory = Arc::new(directory.try_clone().map_err(|_| unavailable())?);
    let profile_path =
        Path::new(DESCRIPTOR_DIRECTORY).join(inherited_directory.as_raw_fd().to_string());
    let (config_directory, arguments) = profile_command(tool);
    let environment = vec![
        (OsString::from(PATH_VARIABLE), OsString::from(SAFE_VENDOR_PATH)),
        (OsString::from(HOME_VARIABLE), profile_path.as_os_str().to_owned()),
        (OsString::from(XDG_CONFIG_DIRECTORY), profile_path.as_os_str().to_owned()),
        (OsString::from(config_directory), profile_path.as_os_str().to_owned()),
    ];
    let launch = WorkerProcessProfile::new_pinned(
        executable,
        arguments.iter().map(OsString::from).collect(),
        environment,
    )
    .map_err(|_| unavailable())?
    .with_working_directory(inherited_directory);
    let authority = Arc::new(ProfileAuthority { path: profile.to_path_buf(), directory, identity });
    let service = Arc::new(
        LeaseService::new(AUTH_PROBE_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .map_err(|_| unavailable())?,
    );
    let worktree = service.register_worktree(authority).map_err(|_| unavailable())?;
    let (process, mut output) = start_owned_auth_probe(
        service,
        worktree,
        WorkerTiming { ttl: AUTH_PROBE_TTL, heartbeat_interval: AUTH_PROBE_HEARTBEAT },
        WorkerProcessLaunch {
            profile: Arc::new(launch),
            input: None,
            limits: WorkerProcessLimits {
                max_runtime: AUTH_PROBE_RUNTIME,
                termination_grace: AUTH_PROBE_STOP_WINDOW,
                drain_deadline: AUTH_PROBE_STOP_WINDOW,
                output_updates: MIN_WORKER_OUTPUT_UPDATES,
            },
        },
    )
    .map_err(|_| unavailable())?;
    let drain = tokio::spawn(async move { while output.recv().await.is_some() {} });
    let outcome = process.wait().await.map_err(|_| unavailable())?;
    drain.await.map_err(|_| unavailable())?;
    Ok(matches!(outcome, WorkerOutcome::Exited { code: SUCCESS_EXIT_CODE }))
}
