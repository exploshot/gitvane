use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde::Serialize;
use shared_errors::Error;
use store::RebuildableEngine;
use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, EngineCompaction, EngineInspection, VerifyFinding,
};

use crate::data_dir;
use crate::reply::{Failure, Output};

const CODE_INDEX_HELP: &str = "Use the code search index instead of the cache";
const INSPECT_ABOUT: &str = "List storage engine keyspaces with record counts and decoded samples";
const VERIFY_ABOUT: &str = "Check engine records, registry and indexes against the file";
const COMPACT_ABOUT: &str = "Compact the engine file; refused while any other process has it open";
const EXPORT_ABOUT: &str = "Export the storage engine to a new file";
const IMPORT_ABOUT: &str = "Import an export file into an empty data directory";
const INSPECT_COMMAND: &str = "store.inspect";
const VERIFY_COMMAND: &str = "store.verify";
const COMPACT_COMMAND: &str = "store.compact";
const DEFAULT_SAMPLE_LIMIT: usize = 3;
const EXPORT_COMMAND: &str = "store.export";
const IMPORT_COMMAND: &str = "store.import";
const ENGINE_MISSING: &str = "no storage engine exists in the data directory";
const NO_FINDINGS: &str = "Engine verified: no findings.\n";
const APP_OPEN: &str =
    "GitVane is open or another gv command uses its data. Close it and run the command again.";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum StoreCommand {
    #[command(about = INSPECT_ABOUT)]
    Inspect {
        #[arg(help = "Only this keyspace", long, value_parser = crate::parse_text)]
        keyspace: Option<String>,
        #[arg(help = "Decoded records shown per keyspace", long, default_value_t = DEFAULT_SAMPLE_LIMIT)]
        samples: usize,
        #[arg(help = CODE_INDEX_HELP, long)]
        code_index: bool,
    },
    #[command(about = VERIFY_ABOUT)]
    Verify {
        #[arg(help = CODE_INDEX_HELP, long)]
        code_index: bool,
    },
    #[command(about = COMPACT_ABOUT)]
    Compact {
        #[arg(help = CODE_INDEX_HELP, long)]
        code_index: bool,
    },
    #[command(about = EXPORT_ABOUT)]
    Export {
        #[arg(help = "Destination file; it must not exist")]
        file: PathBuf,
    },
    #[command(about = IMPORT_ABOUT)]
    Import {
        #[arg(help = "Export file to import")]
        file: PathBuf,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifyReport<'a> {
    findings: &'a [VerifyFinding],
}

pub fn run(command: StoreCommand) -> Result<Output, Failure> {
    run_on_store(command).map_err(|failure| match failure {
        Failure::Local(error @ Error::StoreBusy { .. }) => Failure::Remote {
            code: error.code(),
            class: error.class(),
            message: APP_OPEN.to_owned(),
        },
        other => other,
    })
}

fn run_on_store(command: StoreCommand) -> Result<Output, Failure> {
    let data_dir = data_dir::app_data_dir()?;
    match command {
        StoreCommand::Inspect { keyspace, samples, code_index } => {
            let inspection = store::inspect_cache_engine(
                &data_dir,
                engine(code_index),
                keyspace.as_deref(),
                samples,
            )?;
            Output::new(INSPECT_COMMAND, &inspection, inspection_text(&inspection))
        }
        StoreCommand::Verify { code_index } => {
            let findings = store::verify_cache_engine(&data_dir, engine(code_index))?;
            let text = if findings.is_empty() {
                NO_FINDINGS.to_owned()
            } else {
                findings_text(&findings)?
            };
            Output::new(VERIFY_COMMAND, &VerifyReport { findings: &findings }, text)
        }
        StoreCommand::Compact { code_index } => {
            let compaction = store::compact_cache_engine(&data_dir, engine(code_index))?;
            Output::new(COMPACT_COMMAND, &compaction, compaction_text(&compaction))
        }
        StoreCommand::Export { file } => {
            export(&data_dir, &file)?;
            Output::new(EXPORT_COMMAND, &file, format!("{}\n", file.display()))
        }
        StoreCommand::Import { file } => {
            Engine::import(&file, &store::durable_engine_path(&data_dir))?;
            Output::new(IMPORT_COMMAND, &file, format!("{}\n", file.display()))
        }
    }
}

fn engine(code_index: bool) -> RebuildableEngine {
    if code_index { RebuildableEngine::CodeIndex } else { RebuildableEngine::Cache }
}

fn inspection_text(inspection: &EngineInspection) -> String {
    let mut text = format!(
        "commit counter {}, {} unregistered records\n",
        inspection.commit_counter, inspection.unregistered_records
    );
    for keyspace in &inspection.keyspaces {
        text.push_str(&format!(
            "{}  prefix {}  format {}  {:?}  {} records\n",
            keyspace.name,
            keyspace.prefix_hex,
            keyspace.value_format,
            keyspace.durability,
            keyspace.records
        ));
        for sample in &keyspace.samples {
            text.push_str(&format!(
                "  {}  v{}  {}\n",
                sample.key_hex,
                sample.version,
                crate::views::sanitize(&sample.value)
            ));
        }
    }
    text
}

fn findings_text(findings: &[VerifyFinding]) -> Result<String, Failure> {
    let lines = findings
        .iter()
        .map(|finding| crate::reply::to_value(finding).map(|value| value.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(format!("{}\n", lines.join("\n")))
}

fn compaction_text(compaction: &EngineCompaction) -> String {
    format!(
        "{} -> {} bytes ({})\n",
        compaction.file_bytes_before,
        compaction.file_bytes_after,
        if compaction.reclaimed { "reclaimed" } else { "nothing to reclaim" }
    )
}

fn export(data_dir: &Path, file: &Path) -> Result<(), Error> {
    let path = store::durable_engine_path(data_dir);
    if !path.exists() {
        return Err(Error::Validation { reason: ENGINE_MISSING.to_owned() });
    }
    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS)?;
    let exported = engine.export(file);
    let closed = engine.close();
    exported.and(closed)
}
