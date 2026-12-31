use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use shared_types::preview_images::PreviewImageReference;
use shared_types::preview_services::{PreviewPlanBuild, PreviewServiceRefusal as Refusal};

use crate::preview_registries::{package_registry, secure_hosts};
use crate::preview_services::interpolate;

const SCRATCH_IMAGE: &str = "scratch";
const PRIVATE_MOUNTS: [&str; 2] = ["type=secret", "type=ssh"];
const MOUNT_FLAG: &str = "--mount=";
const FROM_FLAG: &str = "--from=";
const HEREDOC: &str = "<<";
const MAX_CONTEXTS_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_CONTEXTS_ENTRIES: usize = 400_000;
const COPY_BUFFER_BYTES: usize = 64 * 1024;
const FETCHING_INSTRUCTIONS: [&str; 2] = ["RUN", "ADD"];
const APT_COMMANDS: [&str; 2] = ["apt", "apt-get"];
const COMMAND_ENDS: [char; 6] = [';', '&', '|', '(', '"', '\''];
const APT_MIRRORS: [&str; 2] = ["deb.debian.org", "security.debian.org"];
const RELEASE_HOST: &str = "github.com";
const RELEASE_DOWNLOAD_HOSTS: [&str; 2] =
    ["objects.githubusercontent.com", "release-assets.githubusercontent.com"];
const MAX_DOCKERFILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockerfileHosts {
    pub mirrors: BTreeSet<String>,
    pub downloads: BTreeSet<String>,
}

impl DockerfileHosts {
    pub fn all(self) -> impl Iterator<Item = String> {
        self.mirrors.into_iter().chain(self.downloads)
    }
}

pub fn dockerfile_hosts(text: &str) -> DockerfileHosts {
    let mut hosts = DockerfileHosts::default();
    for instruction in instructions(text) {
        let Some((keyword, rest)) = instruction.split_once(char::is_whitespace) else { continue };
        if !FETCHING_INSTRUCTIONS.iter().any(|name| keyword.eq_ignore_ascii_case(name)) {
            continue;
        }
        let mut words = rest.split(|end: char| end.is_whitespace() || COMMAND_ENDS.contains(&end));
        if words.any(|word| APT_COMMANDS.contains(&word)) {
            hosts.mirrors.extend(APT_MIRRORS.map(str::to_owned));
        }
        hosts.downloads.extend(secure_hosts(rest));
    }
    if hosts.downloads.contains(RELEASE_HOST) {
        hosts.downloads.extend(RELEASE_DOWNLOAD_HOSTS.map(str::to_owned));
    }
    hosts
}

fn instructions(text: &str) -> Vec<String> {
    let mut instructions = Vec::new();
    let mut pending = String::new();
    let mut heredocs: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(end) = heredocs.first() {
            if line.trim() == end {
                heredocs.remove(0);
            }
            continue;
        }
        let line = line.trim();
        if line.starts_with('#') || (line.is_empty() && pending.is_empty()) {
            continue;
        }
        if let Some(continued) = line.strip_suffix('\\') {
            pending.push_str(continued);
            continue;
        }
        pending.push_str(line);
        heredocs.extend(pending.split_whitespace().filter_map(|word| {
            let marker = word.strip_prefix(HEREDOC)?.trim_start_matches('-');
            let marker = marker.trim_matches(['"', '\'']);
            marker.starts_with(|first: char| first.is_ascii_alphabetic()).then(|| marker.to_owned())
        }));
        instructions.push(std::mem::take(&mut pending));
    }
    instructions
}

struct Stages<'a> {
    arguments: &'a BTreeMap<String, String>,
    defaults: BTreeMap<String, String>,
    names: BTreeSet<String>,
    bases: Vec<String>,
}

impl Stages<'_> {
    fn use_image(&mut self, image: &str) -> std::result::Result<(), Refusal> {
        let earlier = self.names.contains(&image.to_ascii_lowercase());
        let numbered = image.chars().all(|character| character.is_ascii_digit());
        if image == SCRATCH_IMAGE || earlier || numbered {
            return Ok(());
        }
        if PreviewImageReference::parse(image).is_none() {
            return Err(Refusal::UnresolvedBaseImage(image.to_owned()));
        }
        if !self.bases.iter().any(|base| base == image) {
            self.bases.push(image.to_owned());
        }
        Ok(())
    }

    fn declare(&mut self, declaration: &str) {
        let (name, default) = match declaration.split_once('=') {
            Some((name, default)) => (name, Some(default.trim_matches(['"', '\'']))),
            None => (declaration, None),
        };
        let value = self.arguments.get(name).map(String::as_str).or(default);
        if let Some(value) = value {
            self.defaults.insert(name.to_owned(), value.to_owned());
        }
    }

    fn start(&mut self, rest: &str) -> std::result::Result<(), Refusal> {
        let mut words = rest.split_whitespace().filter(|word| !word.starts_with("--"));
        let written = words.next().ok_or(Refusal::Unreadable)?;
        let mut missing = BTreeSet::new();
        let image = interpolate(written, &self.defaults, &mut missing)
            .filter(|_| missing.is_empty())
            .ok_or_else(|| Refusal::UnresolvedBaseImage(written.to_owned()))?;
        self.use_image(&image)?;
        if let (Some(keyword), Some(name)) = (words.next(), words.next())
            && keyword.eq_ignore_ascii_case("as")
        {
            self.names.insert(name.to_ascii_lowercase());
        }
        Ok(())
    }
}

pub fn dockerfile_bases(
    text: &str,
    arguments: &BTreeMap<String, String>,
) -> std::result::Result<Vec<String>, Refusal> {
    let mut stages =
        Stages { arguments, defaults: BTreeMap::new(), names: BTreeSet::new(), bases: Vec::new() };
    let mut started = false;
    for instruction in instructions(text) {
        let Some((keyword, rest)) = instruction.split_once(char::is_whitespace) else { continue };
        let mut flags = rest.split_whitespace().take_while(|word| word.starts_with("--"));
        match keyword.to_ascii_uppercase().as_str() {
            "ARG" if !started => rest.split_whitespace().for_each(|word| stages.declare(word)),
            "FROM" => {
                started = true;
                stages.start(rest)?;
            }
            "COPY" | "ADD" => {
                if let Some(image) = flags.find_map(|flag| flag.strip_prefix(FROM_FLAG)) {
                    stages.use_image(image)?;
                }
            }
            "RUN" => {
                for mount in flags.filter_map(|flag| flag.strip_prefix(MOUNT_FLAG)) {
                    let mut settings = mount.split(',');
                    if settings.clone().any(|setting| PRIVATE_MOUNTS.contains(&setting)) {
                        return Err(Refusal::BuildSecret);
                    }
                    if let Some(image) = settings.find_map(|setting| setting.strip_prefix("from="))
                    {
                        stages.use_image(image)?;
                    }
                }
            }
            _ => {}
        }
    }
    match stages.bases.is_empty() && !started {
        true => Err(Refusal::Unreadable),
        false => Ok(stages.bases),
    }
}

pub struct ContextBudget {
    pub bytes: u64,
    pub entries: usize,
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self { bytes: MAX_CONTEXTS_BYTES, entries: MAX_CONTEXTS_ENTRIES }
    }
}

struct Context<'a> {
    target: Option<&'a Path>,
    digest: Sha256,
    budget: &'a mut ContextBudget,
}

const UNREADABLE_CONTEXT: &str = "its build context cannot be read";
const LARGE_CONTEXT: &str = "the build contexts are larger than a preview build takes";
const OUTSIDE_CONTEXT: &str = "its build context leaves the repository";

type Copied<T> = std::result::Result<T, &'static str>;

fn uncopied(_: std::io::Error) -> &'static str {
    UNREADABLE_CONTEXT
}

impl Context<'_> {
    fn part(&mut self, part: &[u8]) {
        self.digest.update((part.len() as u64).to_be_bytes());
        self.digest.update(part);
    }

    fn file(&mut self, source: &Path, target: &Path) -> Copied<()> {
        let mut input = std::fs::File::open(source).map_err(uncopied)?;
        let mut output = self
            .target
            .map(|root| std::fs::File::create_new(root.join(target)).map_err(uncopied))
            .transpose()?;
        let permissions = input.metadata().map_err(uncopied)?.permissions();
        let mut content = Sha256::new();
        let mut buffer = vec![0; COPY_BUFFER_BYTES];
        loop {
            let read = input.read(&mut buffer).map_err(uncopied)?;
            if read == 0 {
                break;
            }
            self.budget.bytes = self.budget.bytes.checked_sub(read as u64).ok_or(LARGE_CONTEXT)?;
            content.update(&buffer[..read]);
            if let Some(output) = &mut output {
                std::io::Write::write_all(output, &buffer[..read]).map_err(uncopied)?;
            }
        }
        std::os::unix::fs::PermissionsExt::mode(&permissions)
            .to_be_bytes()
            .iter()
            .for_each(|byte| content.update([*byte]));
        if let Some(output) = &output {
            output.set_permissions(permissions).map_err(uncopied)?;
        }
        self.part(&content.finalize());
        Ok(())
    }

    fn directory(&mut self, source: &Path, relative: &Path) -> Copied<()> {
        if let Some(root) = self.target {
            std::fs::create_dir_all(root.join(relative)).map_err(uncopied)?;
        }
        let mut names = std::fs::read_dir(source)
            .map_err(uncopied)?
            .map(|entry| entry.map(|entry| entry.file_name()).map_err(uncopied))
            .collect::<Copied<Vec<_>>>()?;
        names.sort();
        for name in names {
            self.budget.entries = self.budget.entries.checked_sub(1).ok_or(LARGE_CONTEXT)?;
            let from = source.join(&name);
            let path = relative.join(&name);
            let kind = std::fs::symlink_metadata(&from).map_err(uncopied)?.file_type();
            self.part(path.as_os_str().as_encoded_bytes());
            if kind.is_dir() {
                self.directory(&from, &path)?;
            } else if kind.is_symlink() {
                let link = std::fs::read_link(&from).map_err(uncopied)?;
                self.part(link.as_os_str().as_encoded_bytes());
                if let Some(root) = self.target {
                    std::os::unix::fs::symlink(&link, root.join(&path)).map_err(uncopied)?;
                }
            } else if kind.is_file() {
                self.file(&from, &path)?;
            }
        }
        Ok(())
    }
}

fn inside(workspace: &Path, context: &str) -> Copied<PathBuf> {
    let root = workspace.canonicalize().map_err(uncopied)?;
    let held = root.join(context).canonicalize().map_err(uncopied)?;
    match held.starts_with(&root) {
        true => Ok(held),
        false => Err(OUTSIDE_CONTEXT),
    }
}

pub fn build_tunnel_hosts(
    workspace: &Path,
    builds: &[&PreviewPlanBuild],
    approved: &[String],
) -> std::result::Result<Vec<String>, &'static str> {
    let mut tunnels = BTreeSet::new();
    for build in builds {
        let context = inside(workspace, &build.context)?;
        let held = context.join(&build.dockerfile).canonicalize().map_err(uncopied)?;
        if !held.starts_with(workspace.canonicalize().map_err(uncopied)?) {
            return Err(OUTSIDE_CONTEXT);
        }
        let mut text = String::new();
        std::fs::File::open(held)
            .and_then(|file| file.take(MAX_DOCKERFILE_BYTES).read_to_string(&mut text))
            .map_err(uncopied)?;
        tunnels.extend(
            dockerfile_hosts(&text)
                .downloads
                .into_iter()
                .filter(|host| !package_registry(host) && approved.contains(host)),
        );
    }
    Ok(tunnels.into_iter().collect())
}

pub fn copy_build_context(
    workspace: &Path,
    context: &str,
    target: Option<&Path>,
    budget: &mut ContextBudget,
) -> std::result::Result<String, &'static str> {
    let source = inside(workspace, context)?;
    let mut copied = Context { target, digest: Sha256::new(), budget };
    copied.directory(&source, Path::new(""))?;
    Ok(format!("{:x}", copied.digest.finalize()))
}
