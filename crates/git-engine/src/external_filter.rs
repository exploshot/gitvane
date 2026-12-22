use std::collections::BTreeMap;
use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;

use git2::{Config, Repository};
use shared_errors::Error;

use crate::capped_output::read_capped_output;
use crate::git_environment::{GitEnvironmentPolicy, select_repository_location};
use crate::repository::git_err;

const OPERATION: &str = "clean_filter";
const SHELL: &str = "sh";
const SHELL_COMMAND: &str = "-c";
const FILTER_SECTION: &str = "filter";
const CLEAN: &str = "clean";
const PROCESS: &str = "process";
const REQUIRED: &str = "required";
const MAX_CLEANED_BYTES: usize = 1024 * 1024 * 1024;
const MAX_PACKET_BYTES: usize = 65_516;
const PACKET_HEADER_BYTES: usize = 4;
const PACKET_RADIX: u32 = 16;
const FLUSH_PACKET: &[u8] = b"0000";
const CLIENT_GREETING: [&str; 2] = ["git-filter-client", "version=2"];
const SERVER_GREETING: [&str; 2] = ["git-filter-server", "version=2"];
const CLEAN_CAPABILITY: &str = "capability=clean";
const CLEAN_COMMAND: &str = "command=clean";
const STATUS_PREFIX: &str = "status=";
const STATUS_SUCCESS: &str = "success";
const STATUS_ERROR: &str = "error";
const STATUS_ABORT: &str = "abort";
const NOT_CONFIGURED: &str = "no clean command is configured";
const NO_WORKTREE: &str = "the repository has no worktree";
const NO_PIPES: &str = "the filter has no pipes";
const NOT_CAPABLE: &str = "the filter process does not clean";
const PATH_NOT_UTF8: &str = "the path is not UTF-8";
const PROTOCOL: &str = "the filter process broke the protocol";
const TOO_LARGE: &str = "the filter output exceeds its bound";
const WRITER_FAILED: &str = "the filter input writer failed";

pub(crate) fn with_clean_filters<T>(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let mut filters = CleanFilters { repo, environment, config, processes: BTreeMap::new() };
    let outcome = git2::with_clean_filter(
        &mut |driver: &str, path: &Path, input: &[u8]| filters.clean(driver, path, input),
        run,
    )
    .map_err(|error| git_err(OPERATION, error))?;
    for process in filters.processes.into_values() {
        process
            .finish()
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    }
    outcome
}

struct CleanFilters<'repo> {
    repo: &'repo Repository,
    environment: GitEnvironmentPolicy,
    config: Config,
    processes: BTreeMap<String, FilterProcess>,
}

impl CleanFilters<'_> {
    fn clean(
        &mut self,
        driver: &str,
        path: &Path,
        input: &[u8],
    ) -> Result<Option<Vec<u8>>, git2::Error> {
        let key = |name: &str| format!("{FILTER_SECTION}.{driver}.{name}");
        let required = optional(self.config.get_bool(&key(REQUIRED)))? == Some(true);
        let process = optional(self.config.get_string(&key(PROCESS)))?;
        let command = optional(self.config.get_string(&key(CLEAN)))?;
        let cleaned = match (process, command) {
            (Some(process), _) if !process.is_empty() => {
                self.clean_in_process(process, path, input)
            }
            (None, Some(command)) if !command.is_empty() => self.clean_once(&command, path, input),
            _ => Err(NOT_CONFIGURED.to_owned()),
        };
        match cleaned {
            Ok(content) => Ok(Some(content)),
            Err(reason) if required => {
                Err(git2::Error::from_str(&format!("clean filter '{driver}' failed: {reason}")))
            }
            Err(_) => Ok(None),
        }
    }

    fn spawn(&self, script: &str) -> Result<(Child, ChildStdin, ChildStdout), String> {
        let mut command = Command::new(SHELL);
        select_repository_location(&mut command, self.repo, self.environment)
            .map_err(|error| error.to_string())?;
        let mut child = command
            .arg(SHELL_COMMAND)
            .arg(script)
            .current_dir(self.repo.workdir().ok_or(NO_WORKTREE)?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| error.to_string())?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(NO_PIPES.to_owned());
        };
        Ok((child, input, output))
    }

    fn clean_once(&self, command: &str, path: &Path, input: &[u8]) -> Result<Vec<u8>, String> {
        let (mut child, mut stdin, stdout) = self.spawn(&expand(command, utf8(path)?))?;
        let (written, output) = thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(input));
            let output = read_capped_output(stdout, MAX_CLEANED_BYTES);
            (writer.join(), output)
        });
        let status = child.wait().map_err(|error| error.to_string())?;
        let (content, exceeded) = output.map_err(|error| error.to_string())?;
        match written.map_err(|_| WRITER_FAILED)? {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error.to_string()),
            _ if exceeded => Err(TOO_LARGE.to_owned()),
            _ if !status.success() => Err(status.to_string()),
            _ => Ok(content),
        }
    }

    fn clean_in_process(
        &mut self,
        command: String,
        path: &Path,
        input: &[u8],
    ) -> Result<Vec<u8>, String> {
        let path = utf8(path)?;
        let mut process = match self.processes.remove(&command) {
            Some(process) => process,
            None => {
                let (child, input, output) = self.spawn(&command)?;
                FilterProcess { child, input, output: BufReader::new(output), cleans: None }
            }
        };
        match process.clean(path, input) {
            Ok(answer) => {
                self.processes.insert(command, process);
                answer.map_err(str::to_owned)
            }
            Err(error) => {
                process.stop().map_err(|stop| format!("{error}; {stop}"))?;
                Err(error.to_string())
            }
        }
    }
}

struct FilterProcess {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    cleans: Option<bool>,
}

impl FilterProcess {
    fn clean(&mut self, path: &str, input: &[u8]) -> io::Result<Result<Vec<u8>, &'static str>> {
        let cleans = match self.cleans {
            Some(cleans) => cleans,
            None => self.greet()?,
        };
        self.cleans = Some(cleans);
        if !cleans {
            return Ok(Err(NOT_CAPABLE));
        }
        self.write_list(&[CLEAN_COMMAND, &format!("pathname={path}")])?;
        for chunk in input.chunks(MAX_PACKET_BYTES) {
            self.write_packet(chunk)?;
        }
        self.input.write_all(FLUSH_PACKET)?;
        let mut content = Vec::new();
        let mut status = String::new();
        self.read_status(&mut status)?;
        if status == STATUS_SUCCESS {
            while let Some(packet) = self.read_packet()? {
                content.extend(packet);
                if content.len() > MAX_CLEANED_BYTES {
                    return Err(io::Error::other(TOO_LARGE));
                }
            }
            self.read_status(&mut status)?;
        }
        match status.as_str() {
            STATUS_SUCCESS => Ok(Ok(content)),
            STATUS_ERROR => Ok(Err(STATUS_ERROR)),
            STATUS_ABORT => {
                self.cleans = Some(false);
                Ok(Err(STATUS_ABORT))
            }
            _ => Err(io::Error::other(PROTOCOL)),
        }
    }

    fn greet(&mut self) -> io::Result<bool> {
        self.write_list(&CLIENT_GREETING)?;
        if self.read_list()? != SERVER_GREETING {
            return Err(io::Error::other(PROTOCOL));
        }
        self.write_list(&[CLEAN_CAPABILITY])?;
        Ok(self.read_list()?.iter().any(|capability| capability == CLEAN_CAPABILITY))
    }

    fn write_packet(&mut self, data: &[u8]) -> io::Result<()> {
        let mut packet = format!("{:04x}", data.len() + PACKET_HEADER_BYTES).into_bytes();
        packet.extend_from_slice(data);
        self.input.write_all(&packet)
    }

    fn write_list(&mut self, lines: &[&str]) -> io::Result<()> {
        for line in lines {
            self.write_packet(format!("{line}\n").as_bytes())?;
        }
        self.input.write_all(FLUSH_PACKET)
    }

    fn read_packet(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut header = [0; PACKET_HEADER_BYTES];
        self.output.read_exact(&mut header)?;
        let length = std::str::from_utf8(&header)
            .map_err(io::Error::other)
            .and_then(|text| usize::from_str_radix(text, PACKET_RADIX).map_err(io::Error::other))?;
        if length == 0 {
            return Ok(None);
        }
        let length =
            length.checked_sub(PACKET_HEADER_BYTES).ok_or_else(|| io::Error::other(PROTOCOL))?;
        let mut data = vec![0; length];
        self.output.read_exact(&mut data)?;
        Ok(Some(data))
    }

    fn read_list(&mut self) -> io::Result<Vec<String>> {
        let mut lines = Vec::new();
        while let Some(packet) = self.read_packet()? {
            let line = String::from_utf8(packet).map_err(io::Error::other)?;
            lines.push(line.trim_end_matches('\n').to_owned());
        }
        Ok(lines)
    }

    fn read_status(&mut self, status: &mut String) -> io::Result<()> {
        for line in self.read_list()? {
            if let Some(latest) = line.strip_prefix(STATUS_PREFIX) {
                latest.clone_into(status);
            }
        }
        Ok(())
    }

    fn finish(self) -> io::Result<()> {
        let Self { mut child, input, output, .. } = self;
        drop((input, output));
        child.wait().map(|_| ())
    }

    fn stop(mut self) -> io::Result<()> {
        self.child.kill()?;
        self.finish()
    }
}

fn optional<T>(value: Result<T, git2::Error>) -> Result<Option<T>, git2::Error> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn utf8(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| PATH_NOT_UTF8.to_owned())
}

fn expand(command: &str, path: &str) -> String {
    let quoted = format!("'{}'", path.replace('\'', "'\\''"));
    let parts: Vec<_> = command.split("%%").map(|part| part.replace("%f", &quoted)).collect();
    parts.join("%")
}
