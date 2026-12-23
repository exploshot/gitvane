use rustix::fs::{Dir, Mode, OFlags, RenameFlags, mkdirat, open, openat, renameat_with};
use rustix::io::Errno;
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::account_registry::{AccountId, AccountProfile, AccountToolKind};
use shared_types::agent_tooling::CliSessionId;
use std::ffi::{OsStr, OsString};
use std::fs::{File, Permissions};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const SESSION_FILE_MODE: u32 = 0o600;
const FOREIGN_WRITE_MODE: u32 = 0o022;
const SINGLE_LINK: u64 = 1;
const MAX_SESSION_ENTRIES: usize = 100_000;
const CLAUDE_SESSIONS: &str = "projects";
const CLAUDE_LEVELS: &[Option<usize>] = &[None];
const CODEX_SESSIONS: &str = "sessions";
const CODEX_LEVELS: &[Option<usize>] = &[Some(4), Some(2), Some(2)];
const CODEX_SESSION_PREFIX: &str = "rollout-";
const CODEX_SESSION_SUFFIXES: [&str; 2] = [".jsonl", ".jsonl.zst"];
const CODEX_TIMESTAMP_FORM: &[u8] = b"0000-00-00T00-00-00";

struct SessionFile {
    directory: OwnedFd,
    path: PathBuf,
    name: OsString,
    file: File,
}

struct SessionSearch<'a> {
    tool: AccountToolKind,
    session: &'a str,
    entries: usize,
    found: Vec<SessionFile>,
}

fn refused() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::PathRejected }
}

fn open_directory(parent: &OwnedFd, name: &OsStr) -> Result<Option<OwnedFd>> {
    match openat(parent, name, DIRECTORY_FLAGS, Mode::empty()) {
        Ok(directory) => Ok(Some(directory)),
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => Ok(None),
        Err(_) => Err(refused()),
    }
}

fn is_codex_session(name: &str, session: &str) -> bool {
    CODEX_SESSION_SUFFIXES
        .iter()
        .filter_map(|suffix| {
            name.strip_prefix(CODEX_SESSION_PREFIX)?
                .strip_suffix(suffix)?
                .strip_suffix(session)?
                .strip_suffix('-')
        })
        .any(|timestamp| {
            timestamp.len() == CODEX_TIMESTAMP_FORM.len()
                && timestamp.bytes().zip(CODEX_TIMESTAMP_FORM).all(|(byte, form)| {
                    if *form == b'0' { byte.is_ascii_digit() } else { byte == *form }
                })
        })
}

impl SessionSearch<'_> {
    fn profile(&mut self, profile: &OwnedFd) -> Result<()> {
        let (top, levels) = match self.tool {
            AccountToolKind::ClaudeCode => (CLAUDE_SESSIONS, CLAUDE_LEVELS),
            AccountToolKind::Codex => (CODEX_SESSIONS, CODEX_LEVELS),
            AccountToolKind::Antigravity => return Err(refused()),
        };
        match open_directory(profile, OsStr::new(top))? {
            Some(directory) => self.visit(directory, Path::new(top), levels),
            None => Ok(()),
        }
    }

    fn visit(&mut self, directory: OwnedFd, path: &Path, levels: &[Option<usize>]) -> Result<()> {
        let Some((digits, deeper)) = levels.split_first() else {
            return self.collect(&directory, path);
        };
        for name in self.names(&directory)? {
            if digits.is_some_and(|count| {
                name.len() != count || !name.as_bytes().iter().all(u8::is_ascii_digit)
            }) {
                continue;
            }
            if let Some(child) = open_directory(&directory, &name)? {
                self.visit(child, &path.join(&name), deeper)?;
            }
        }
        Ok(())
    }

    fn names(&mut self, directory: &OwnedFd) -> Result<Vec<OsString>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(directory).map_err(|_| refused())? {
            let entry = entry.map_err(|_| refused())?;
            let name = entry.file_name().to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            self.entries += 1;
            if self.entries > MAX_SESSION_ENTRIES {
                return Err(refused());
            }
            names.push(OsString::from_vec(name.to_vec()));
        }
        Ok(names)
    }

    fn collect(&mut self, directory: &OwnedFd, path: &Path) -> Result<()> {
        let names = if self.tool == AccountToolKind::Codex {
            let mut names = self.names(directory)?;
            names.retain(|name| {
                name.to_str().is_some_and(|name| is_codex_session(name, self.session))
            });
            names
        } else {
            vec![OsString::from(format!("{}.jsonl", self.session))]
        };
        for name in names {
            let file = match openat(directory, &name, FILE_FLAGS, Mode::empty()) {
                Ok(file) => File::from(file),
                Err(Errno::NOENT) => continue,
                Err(_) => return Err(refused()),
            };
            let metadata = file.metadata().map_err(|_| refused())?;
            if !metadata.is_file()
                || metadata.uid() != rustix::process::geteuid().as_raw()
                || metadata.nlink() != SINGLE_LINK
                || metadata.mode() & FOREIGN_WRITE_MODE != 0
            {
                return Err(refused());
            }
            self.found.push(SessionFile {
                directory: directory.try_clone().map_err(|_| refused())?,
                path: path.to_path_buf(),
                name,
                file,
            });
        }
        Ok(())
    }
}

impl SessionFile {
    fn move_below(&self, profile: OwnedFd) -> Result<()> {
        let mut target = profile;
        for component in &self.path {
            match mkdirat(&target, component, Mode::RWXU) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(_) => return Err(refused()),
            }
            target = open_directory(&target, component)?.ok_or_else(refused)?;
        }
        self.file
            .set_permissions(Permissions::from_mode(SESSION_FILE_MODE))
            .map_err(|_| refused())?;
        renameat_with(&self.directory, &self.name, &target, &self.name, RenameFlags::NOREPLACE)
            .map_err(|_| refused())
    }
}

pub fn place_cli_session(
    root: &Path,
    accounts: &[AccountProfile],
    current: &AccountId,
    session: &CliSessionId,
) -> Result<()> {
    let account = accounts.iter().find(|profile| profile.id == *current).ok_or_else(refused)?;
    crate::model_lanes::checked_profile_directory(root, account)?;
    let root = open(root, DIRECTORY_FLAGS, Mode::empty()).map_err(|_| refused())?;
    let target =
        open_directory(&root, OsStr::new(&account.directory_name()))?.ok_or_else(refused)?;
    let mut search = SessionSearch {
        tool: account.tool,
        session: session.as_str(),
        entries: 0,
        found: Vec::new(),
    };
    search.profile(&target)?;
    match search.found.len() {
        0 => {}
        1 => return Ok(()),
        _ => return Err(refused()),
    }
    for other in accounts.iter().filter(|other| other.id != *current && other.tool == account.tool)
    {
        if let Some(profile) = open_directory(&root, OsStr::new(&other.directory_name()))? {
            search.profile(&profile)?;
        }
    }
    let [source] = search.found.as_slice() else {
        return Err(refused());
    };
    source.move_below(target)
}
