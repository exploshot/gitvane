use std::collections::HashMap;
use std::path::{Path, PathBuf};

use jj_lib::config::{
    ConfigGetResultExt as _, ConfigLayer, ConfigResolutionContext, ConfigSource, StackedConfig,
    resolve,
};
use jj_lib::fileset::{FilesetAliasesMap, FilesetDiagnostics, FilesetParseContext, parse};
use jj_lib::matchers::Matcher;
use jj_lib::settings::{HumanByteSize, UserSettings};
use jj_lib::ui_path::RepoPathUiConverter;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::CommitIdentity;

use crate::read::{refused, unreadable};

const WITHOUT_PROGRAMS: &str = r#"
fsmonitor.backend = "none"
git.executable-path = "/dev/null/absent"
signing.backend = "none"
signing.backends.gpg.program = "/dev/null/absent"
signing.backends.gpgsm.program = "/dev/null/absent"
signing.backends.ssh.program = "/dev/null/absent"
"#;
const USER_NAME: &str = "user.name";
const USER_EMAIL: &str = "user.email";
const AUTO_TRACK: &str = "snapshot.auto-track";
const MAX_NEW_FILE: &str = "snapshot.max-new-file-size";
const OPERATION_USER: &str = "operation.username";
const OPERATION_HOST: &str = "operation.hostname";
const FOLLOWED: [&str; 8] = [
    USER_NAME,
    USER_EMAIL,
    AUTO_TRACK,
    MAX_NEW_FILE,
    "working-copy.eol-conversion",
    "working-copy.exec-bit-change",
    "git.write-change-id-header",
    "ui.conflict-marker-style",
];
const EVERY_FILE: &str = "all()";
const MAX_NEW_FILE_BYTES: u64 = 1024 * 1024;
const STORE: &str = ".jj/repo";
const CONTROL: &str = ".jj";
const CONFIG_FILE: &str = "config.toml";
const CONFIG_EXTENSION: &str = "toml";
const CONFIG_ID_CHARACTERS: usize = 20;
const CHOSEN_FILES: &str = "JJ_CONFIG";
const CONFIG_HOME: &str = "XDG_CONFIG_HOME";
const HOME: &str = "HOME";
const USER: &str = "USER";
const HOME_FILE: &str = ".jjconfig.toml";
const DEFAULT_CONFIG_HOME: &str = ".config";
const SYSTEM_DIRECTORY: &str = "/etc/jj";
const PARTS: &str = "conf.d";
const OVERRIDES: [(&str, &str); 2] = [("JJ_USER", USER_NAME), ("JJ_EMAIL", USER_EMAIL)];

pub(crate) struct NewFiles {
    pub(crate) tracked: Box<dyn Matcher>,
    pub(crate) largest: u64,
}

pub(crate) fn store_directory(root: &Path) -> Result<PathBuf, Error> {
    let store = root.join(STORE);
    if !store.is_file() {
        return Ok(store);
    }
    let elsewhere = std::fs::read_to_string(&store).map_err(unreadable)?;
    Ok(root.join(CONTROL).join(elsewhere))
}

pub(crate) fn settings(
    root: &Path,
    otherwise: Option<&CommitIdentity>,
) -> Result<UserSettings, Error> {
    let mut config = StackedConfig::with_defaults();
    let mut base = ConfigLayer::empty(ConfigSource::EnvBase);
    if let Some(identity) = otherwise {
        base.set_value(USER_NAME, identity.name.as_str()).map_err(unreadable)?;
        base.set_value(USER_EMAIL, identity.email.as_str()).map_err(unreadable)?;
    }
    if let Some(user) = std::env::var_os(USER).and_then(|user| user.into_string().ok()) {
        base.set_value(OPERATION_USER, user).map_err(unreadable)?;
    }
    let host = rustix::system::uname().nodename().to_string_lossy().into_owned();
    base.set_value(OPERATION_HOST, host.as_str()).map_err(unreadable)?;
    config.add_layer(base);
    config.add_layer(followed(root, &host)?);
    let mut overrides = ConfigLayer::empty(ConfigSource::EnvOverrides);
    for (variable, name) in OVERRIDES {
        if let Some(value) = std::env::var_os(variable).and_then(|value| value.into_string().ok()) {
            overrides.set_value(name, value).map_err(unreadable)?;
        }
    }
    config.add_layer(overrides);
    config.add_layer(
        ConfigLayer::parse(ConfigSource::CommandArg, WITHOUT_PROGRAMS).map_err(unreadable)?,
    );
    UserSettings::from_config_and_home_dir(config, None).map_err(unreadable)
}

pub(crate) fn new_files(root: &Path, settings: &UserSettings) -> Result<NewFiles, Error> {
    let config = settings.config();
    let chosen: Option<String> = config.get(AUTO_TRACK).optional().map_err(unreadable)?;
    let path_converter = RepoPathUiConverter::Fs { cwd: root.to_owned(), base: root.to_owned() };
    let context = FilesetParseContext {
        aliases_map: &FilesetAliasesMap::new(),
        path_converter: &path_converter,
    };
    let text = match &chosen {
        Some(text) => text.as_str(),
        None => EVERY_FILE,
    };
    let tracked =
        parse(&mut FilesetDiagnostics::new(), text, &context).map_err(unreadable)?.to_matcher();
    let largest = config
        .get_value_with(MAX_NEW_FILE, HumanByteSize::try_from)
        .optional()
        .map_err(unreadable)?
        .map_or(MAX_NEW_FILE_BYTES, |size| size.0);
    Ok(NewFiles { tracked, largest })
}

fn followed(root: &Path, hostname: &str) -> Result<ConfigLayer, Error> {
    let mut written = StackedConfig::empty();
    for (source, path) in config_files(root)? {
        if path.is_file() {
            written.add_layer(ConfigLayer::load_from_file(source, path).map_err(unreadable)?);
        }
    }
    let home = set(HOME);
    let store = store_directory(root)?;
    let environment: HashMap<String, String> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let context = ConfigResolutionContext {
        home_dir: home.as_deref(),
        repo_path: Some(&store),
        workspace_path: Some(root),
        commit_backend_name: None,
        command: None,
        hostname,
        environment: &environment,
    };
    let resolved = resolve(&written, &context).map_err(unreadable)?;
    let mut followed = ConfigLayer::empty(ConfigSource::User);
    for name in FOLLOWED {
        if let Some(value) = resolved.get_value(name).optional().map_err(unreadable)? {
            followed.set_value(name, value).map_err(unreadable)?;
        }
    }
    Ok(followed)
}

fn config_files(root: &Path) -> Result<Vec<(ConfigSource, PathBuf)>, Error> {
    let home = set(HOME);
    let personal = set(CONFIG_HOME)
        .filter(|directory| directory.is_absolute())
        .or_else(|| home.as_ref().map(|home| home.join(DEFAULT_CONFIG_HOME)))
        .map(|directory| directory.join("jj"));
    let mut files = Vec::new();
    let mut add = |source, path| -> Result<(), Error> {
        files.extend(in_order(path)?.into_iter().map(|path| (source, path)));
        Ok(())
    };
    match std::env::var_os(CHOSEN_FILES) {
        Some(chosen) => {
            for path in std::env::split_paths(&chosen).filter(|path| !path.as_os_str().is_empty()) {
                add(ConfigSource::User, path)?;
            }
        }
        None => {
            let system = Path::new(SYSTEM_DIRECTORY);
            add(ConfigSource::System, system.join(CONFIG_FILE))?;
            add(ConfigSource::System, system.join(PARTS))?;
            if let Some(home) = &home {
                add(ConfigSource::User, home.join(HOME_FILE))?;
            }
            if let Some(personal) = &personal {
                add(ConfigSource::User, personal.join(CONFIG_FILE))?;
                add(ConfigSource::User, personal.join(PARTS))?;
            }
        }
    }
    let control = root.join(CONTROL);
    for (source, holder, id_file, old_file, kept_in) in [
        (ConfigSource::Repo, store_directory(root)?, "config-id", CONFIG_FILE, "repos"),
        (
            ConfigSource::Workspace,
            control,
            "workspace-config-id",
            "workspace-config.toml",
            "workspaces",
        ),
    ] {
        let id_file = holder.join(id_file);
        if !id_file.is_file() {
            files.push((source, holder.join(old_file)));
            continue;
        }
        let id = std::fs::read_to_string(&id_file).map_err(unreadable)?;
        if id.len() != CONFIG_ID_CHARACTERS || !id.chars().all(|digit| digit.is_ascii_hexdigit()) {
            return Err(refused(JujutsuRefusal::Unreadable, id_file.display().to_string()));
        }
        files.extend(
            personal.iter().map(|root| (source, root.join(kept_in).join(&id).join(CONFIG_FILE))),
        );
    }
    Ok(files)
}

fn in_order(path: PathBuf) -> Result<Vec<PathBuf>, Error> {
    if !path.is_dir() {
        return Ok(vec![path]);
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&path).map_err(unreadable)? {
        let path = entry.map_err(unreadable)?.path();
        if path.extension().is_some_and(|extension| extension == CONFIG_EXTENSION) {
            files.push(path);
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn set(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}
