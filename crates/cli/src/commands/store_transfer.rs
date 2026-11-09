use std::path::{Path, PathBuf};

use clap::Subcommand;
use shared_errors::Error;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};

use crate::reply::{Failure, Output};

const ENGINE_FILE_NAME: &str = "engine.redb";
const EXPORT_COMMAND: &str = "store.export";
const IMPORT_COMMAND: &str = "store.import";
const ENGINE_MISSING: &str = "no storage engine exists in the data directory";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum StoreCommand {
    #[command(about = "Export the storage engine to a new file")]
    Export {
        #[arg(help = "Destination file; it must not exist")]
        file: PathBuf,
    },
    #[command(about = "Import an export file into an empty data directory")]
    Import {
        #[arg(help = "Export file to import")]
        file: PathBuf,
    },
}

fn engine_path() -> Result<PathBuf, Error> {
    Ok(crate::data_dir::app_data_dir()?.join(ENGINE_FILE_NAME))
}

fn export(file: &Path) -> Result<(), Error> {
    let path = engine_path()?;
    if !path.exists() {
        return Err(Error::Validation { reason: ENGINE_MISSING.to_owned() });
    }
    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS)?;
    let exported = engine.export(file);
    let closed = engine.close();
    exported.and(closed)
}

pub fn run(command: StoreCommand) -> Result<Output, Failure> {
    match command {
        StoreCommand::Export { file } => {
            export(&file)?;
            Output::new(EXPORT_COMMAND, &file, format!("{}\n", file.display()))
        }
        StoreCommand::Import { file } => {
            Engine::import(&file, &engine_path()?)?;
            Output::new(IMPORT_COMMAND, &file, format!("{}\n", file.display()))
        }
    }
}
