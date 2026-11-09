use clap::Subcommand;
use serde::Serialize;
use store::engine::{EngineCompaction, EngineInspection, VerifyFinding};

use crate::data_dir;
use crate::reply::{Failure, Output};

const INSPECT_ABOUT: &str = "List storage engine keyspaces with record counts and decoded samples";
const VERIFY_ABOUT: &str = "Check engine records, registry and indexes against the file";
const COMPACT_ABOUT: &str = "Compact the engine file; refused while any other process has it open";
const INSPECT_COMMAND: &str = "store.inspect";
const VERIFY_COMMAND: &str = "store.verify";
const COMPACT_COMMAND: &str = "store.compact";
const DEFAULT_SAMPLE_LIMIT: usize = 3;
const NO_FINDINGS: &str = "Engine verified: no findings.\n";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum StoreCommand {
    #[command(about = INSPECT_ABOUT)]
    Inspect {
        #[arg(help = "Only this keyspace", long, value_parser = crate::parse_text)]
        keyspace: Option<String>,
        #[arg(help = "Decoded records shown per keyspace", long, default_value_t = DEFAULT_SAMPLE_LIMIT)]
        samples: usize,
    },
    #[command(about = VERIFY_ABOUT)]
    Verify,
    #[command(about = COMPACT_ABOUT)]
    Compact,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifyReport<'a> {
    findings: &'a [VerifyFinding],
}

pub fn run(command: StoreCommand) -> Result<Output, Failure> {
    let data_dir = data_dir::app_data_dir()?;
    match command {
        StoreCommand::Inspect { keyspace, samples } => {
            let inspection = store::inspect_cache_engine(&data_dir, keyspace.as_deref(), samples)?;
            Output::new(INSPECT_COMMAND, &inspection, inspection_text(&inspection))
        }
        StoreCommand::Verify => {
            let findings = store::verify_cache_engine(&data_dir)?;
            let text = if findings.is_empty() {
                NO_FINDINGS.to_owned()
            } else {
                findings_text(&findings)?
            };
            Output::new(VERIFY_COMMAND, &VerifyReport { findings: &findings }, text)
        }
        StoreCommand::Compact => {
            let compaction = store::compact_cache_engine(&data_dir)?;
            Output::new(COMPACT_COMMAND, &compaction, compaction_text(&compaction))
        }
    }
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
