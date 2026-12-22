use crate::quote::push_quoted;
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Subcommand;
use workspace_runtime::code_index::{
    CodeIndexReport, CodeSearchReport, DEFAULT_CODE_SEARCH_LIMIT, MAX_CODE_SEARCH_LIMIT,
};
use workspace_runtime::reads::ReadOperation;

const SEARCH_ABOUT: &str = "Rank code at HEAD by relevance to words or identifiers";
const SEARCH_QUERY_HELP: &str = "Words or identifiers to look for";
const SEARCH_LIMIT_HELP: &str = "Maximum number of results";
const INDEX_ABOUT: &str = "Bring the code search index up to date with HEAD";
const SEARCH_COMMAND: &str = "code.search";
const INDEX_COMMAND: &str = "code.index";
const NO_MATCH: &str = "no matching code\n";
const PROGRESS_LABEL: &str = "Code index";
const MORE_MATCHES_NOTE: &str = "more code matches; raise --limit or narrow the query";
const INCOMPLETE_NOTE: &str = "the code index does not cover every file at HEAD";
const OVER_BUDGET_NOTE: &str = "the code index reached its size limit";

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum CodeCommand {
    #[command(about = SEARCH_ABOUT)]
    Search {
        #[arg(help = SEARCH_QUERY_HELP, value_parser = crate::parse_text)]
        query: String,
        #[arg(
            long,
            help = SEARCH_LIMIT_HELP,
            default_value_t = DEFAULT_CODE_SEARCH_LIMIT,
            value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_CODE_SEARCH_LIMIT)),
        )]
        limit: u32,
    },
    #[command(about = INDEX_ABOUT)]
    Index,
}

pub async fn run(command: CodeCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        CodeCommand::Search { query, limit } => search(target, query, limit).await,
        CodeCommand::Index => {
            let report = index(target).await?;
            let text = format!(
                "{} indexed, {} skipped, {} remaining\n",
                report.indexed, report.skipped, report.remaining
            );
            let warning = report.over_budget.then(|| OVER_BUDGET_NOTE.to_owned());
            Ok(Output::new(
                INDEX_COMMAND,
                &OperationResult { operation: INDEX_COMMAND, data: report },
                text,
            )?
            .with_warning(warning))
        }
    }
}

async fn search(target: &Target, query: String, limit: u32) -> Result<Output, Failure> {
    let request = ReadOperation::CodeSearch { query, limit };
    let mut report = target.read_code(request.clone()).await?.into_code_search()?;
    if !report.complete {
        index(target).await?;
        report = target.read_code(request).await?.into_code_search()?;
    }
    let text = search_text(&report);
    let notes: Vec<&str> = [
        report.truncated.then_some(MORE_MATCHES_NOTE),
        (!report.complete).then_some(INCOMPLETE_NOTE),
    ]
    .into_iter()
    .flatten()
    .collect();
    let warning = (!notes.is_empty()).then(|| notes.join("; "));
    Ok(Output::new(
        SEARCH_COMMAND,
        &OperationResult { operation: SEARCH_COMMAND, data: report },
        text,
    )?
    .with_warning(warning))
}

fn search_text(report: &CodeSearchReport) -> String {
    if report.hits.is_empty() {
        return NO_MATCH.to_owned();
    }
    let mut text = String::new();
    for hit in &report.hits {
        push_quoted(&mut text, &hit.path, false);
        text.push_str(&format!(
            ":{}-{} {} {:.3}\n{}\n\n",
            hit.first_line, hit.last_line, hit.blob_oid, hit.score, hit.text
        ));
    }
    text
}

async fn index(target: &Target) -> Result<CodeIndexReport, Failure> {
    let mut total = CodeIndexReport { remaining: u32::MAX, ..Default::default() };
    loop {
        let slice =
            target.read_code(ReadOperation::CodeIndexBuild {}).await?.into_code_index_build()?;
        let advanced = slice.remaining < total.remaining;
        total = CodeIndexReport {
            indexed: total.indexed.saturating_add(slice.indexed),
            skipped: total.skipped.saturating_add(slice.skipped),
            ..slice
        };
        if slice.remaining == 0 || slice.over_budget || !advanced {
            return Ok(total);
        }
        eprintln!("{PROGRESS_LABEL}: {} files left", slice.remaining);
    }
}
