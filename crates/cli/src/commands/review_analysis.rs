use std::path::PathBuf;
use std::sync::Arc;

use clap::Subcommand;
use git_engine::open_change_source;
use gitvane_core::review_analysis::{
    FitGap, FitReport, HunkWalk, WalkUnit, current_review_analysis_scope,
    get_review_analysis_manifest, get_review_analysis_page, get_review_file_diff_for_review,
    get_review_fit, line_naming, local_fit, rank_pull_request_inbox,
    resolve_review_pull_request_id,
};
use shared_errors::Error;
use shared_types::{FitTarget, LocalChange, ReviewAnalysisScope, WorkspaceReview};
use workspace_runtime::repository_scope::RepositoryScope;

use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

use super::review::parse_payload;

const REMOTE_SCHEME: &str = "remote";
const INVALID_REVIEW: &str = "review identity is invalid";
const INVALID_SCOPE: &str = "review analysis scope is invalid";
const DIFF_UNAVAILABLE: &str = "review diff is unavailable\n";
const PROGRESS_UNAVAILABLE: &str = "review precompute progress is unavailable";
const CURRENT_DIRECTORY_OPERATION: &str = "review_analysis_current_directory";

const FIT_FOUND: &str = "found in the code";
const FIT_WITHOUT_HEAD: &str =
    "The exact lines need the head commit in the repository of the current folder";

fn fit_gap(gap: FitGap) -> &'static str {
    match gap {
        FitGap::Unconnected => "nothing found that connects it",
        FitGap::Unused => "nothing found that uses it",
        FitGap::Untested => "nothing found that tests it",
    }
}

type HeadText<'a> = dyn Fn(&str) -> Option<String> + 'a;

fn line_of(unit: &WalkUnit, name: &str, read: &HeadText<'_>) -> Option<u32> {
    let text = read(&unit.path)?;
    let numbered = (1..)
        .zip(text.lines())
        .filter(|(line, _)| unit.lines.is_none_or(|(first, last)| (first..=last).contains(line)));
    line_naming(numbered, name)
}

fn fit_text(report: &FitReport<'_>, read: &HeadText<'_>) -> String {
    let place = |unit: usize, name: Option<&str>| match report.units.get(unit) {
        Some(unit) => {
            let named = name.and_then(|name| line_of(unit, name, read));
            match named.or(unit.lines.map(|(first, _)| first)) {
                Some(line) => format!("{}:{line}", views::sanitize(&unit.path)),
                None => views::sanitize(&unit.path).to_string(),
            }
        }
        None => String::new(),
    };
    let mut lines = Vec::new();
    for step in &report.steps {
        lines.push(views::sanitize(&step.title).to_string());
        for part in &step.parts {
            lines.push(format!("  {}", place(part.unit, None)));
            for link in &part.links {
                let direction = if link.incoming { "from" } else { "to" };
                let name = link.via.as_deref();
                let here = name
                    .into_iter()
                    .map(|name| format!(" at {}", place(part.unit, Some(name))))
                    .collect::<String>();
                let via = name.map(|name| views::sanitize(name).to_string());
                lines.push(format!(
                    "    {direction} {} {} {}{here} ({FIT_FOUND})",
                    place(link.unit, name),
                    link.kind.name(),
                    via.iter().map(String::as_str).collect::<String>(),
                ));
            }
            if part.more_links > 0 {
                lines.push(format!("    {} more connections", part.more_links));
            }
            lines.extend(part.gaps.iter().map(|gap| format!("    {}", fit_gap(*gap))));
        }
    }
    lines.join("\n")
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AnalysisCommand {
    #[command(about = "Start review analysis")]
    Start {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
    },
    #[command(about = "Resolve a review analysis selection")]
    Resolve {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
    },
    #[command(about = "Read the review analysis manifest")]
    Manifest {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
    },
    #[command(about = "Read a page of review analysis")]
    Page {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
        #[arg(long, help = "File page number to read")]
        ordinal: u32,
    },
    #[command(about = "Show how the changed parts of a review fit together")]
    #[command(group = clap::ArgGroup::new("change").required(true))]
    Fit {
        #[arg(long, group = "change", value_parser = crate::parse_text, help = "JSON review selection")]
        review: Option<String>,
        #[arg(long, group = "change", help = "Uncommitted changes of this repository")]
        unfinished: bool,
        #[arg(long, group = "change", help = "This branch against the default branch")]
        branch: bool,
    },
    #[command(about = "Rank review analysis findings")]
    Rank,
    #[command(about = "Read a file diff from review analysis")]
    FileDiff {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review analysis scope")]
        scope: String,
        #[arg(long, value_parser = crate::parse_text, help = "Review file to inspect")]
        file_id: String,
    },
    #[command(about = "Read review analysis progress")]
    Progress {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
        #[arg(long, value_parser = crate::parse_text, help = "Commit at the review head")]
        head_oid: String,
    },
}

impl AnalysisCommand {
    pub fn detached(&self) -> bool {
        true
    }
}

fn repository_scope_path(chosen: Option<&std::path::Path>) -> Result<String, Failure> {
    let start = match chosen {
        Some(path) => path.to_path_buf(),
        None => std::env::current_dir().map_err(|error| Error::Repo {
            operation: CURRENT_DIRECTORY_OPERATION,
            path: None,
            detail: error.to_string(),
        })?,
    };
    let root = git_engine::discover_repository_root(&start, true)?;
    Ok(root.to_string_lossy().into_owned())
}

fn fit_output(walk: &HunkWalk, read: &HeadText<'_>) -> Result<Output, Failure> {
    let report = FitReport { steps: walk.fit(), units: &walk.units };
    let text = fit_text(&report, read);
    Output::new("review.analysis.fit", &report, text)
}

fn local_fit_output(path: &str, unfinished: bool) -> Result<Output, Failure> {
    let change = if unfinished { LocalChange::Unfinished } else { LocalChange::Branch };
    let found = local_fit(path, change)?;
    let mut walk = HunkWalk::default();
    for page in &found.pages {
        walk.extend(page);
    }
    fit_output(&walk, &|path| found.texts.get(path).cloned())
}

async fn repository_scope(global: &GlobalArgs) -> Result<Arc<RepositoryScope>, Failure> {
    if global.remote.is_some() {
        return Ok(Arc::new(RepositoryScope::default()));
    }
    if global.repo.is_none() {
        let current = std::env::current_dir().map_err(|error| Error::Repo {
            operation: CURRENT_DIRECTORY_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
        match git_engine::discover_repository_root(&current, true) {
            Ok(_) => {}
            Err(Error::RepositoryNotFound { .. }) => {
                return Ok(Arc::new(RepositoryScope::default()));
            }
            Err(error) => return Err(error.into()),
        }
    }
    let target = Target::open(global).await?;
    let scope = target.local()?.scope();
    target.close().await?;
    Ok(scope)
}

pub async fn run_global(command: AnalysisCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if let AnalysisCommand::Fit { review: None, unfinished, .. } = command {
        if global.remote.is_some() {
            return Err(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }.into());
        }
        return local_fit_output(&repository_scope_path(global.repo.as_deref())?, unfinished);
    }
    let app_data_dir = data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&app_data_dir)?);
    let service = super::pr::provider_service(&sql)?;
    service.restore().await?;
    let scope =
        if matches!(&command, AnalysisCommand::Start { .. } | AnalysisCommand::FileDiff { .. }) {
            repository_scope(global).await?
        } else {
            Arc::new(RepositoryScope::default())
        };
    run_with_context(command, app_data_dir, &sql, &service, scope).await
}

pub async fn run_with_context(
    command: AnalysisCommand,
    app_data_dir: PathBuf,
    sql: &Arc<store::SqlStore>,
    service: &gitvane_core::provider_service::ProviderService,
    repository_scope: Arc<RepositoryScope>,
) -> Result<Output, Failure> {
    match command {
        AnalysisCommand::Start { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let manifest = gitvane_core::review_analysis_start::start_review_analysis(
                review,
                app_data_dir,
                sql,
                service,
                repository_scope,
                gitvane_core::review_analysis_start::ReviewObservers {
                    progress: Arc::new(|_| Ok(())),
                    pages: None,
                },
            )
            .await?;
            let text = format!(
                "{}\n{} files\n",
                views::sanitize(&manifest.summary),
                manifest.file_ids.len()
            );
            Output::new("review.analysis.start", &manifest, text)
        }
        AnalysisCommand::Manifest { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let manifest = get_review_analysis_manifest(&review, sql, service).await?;
            let text = format!(
                "{}\n{} files\n",
                views::sanitize(&manifest.summary),
                manifest.file_ids.len()
            );
            Output::new("review.analysis.manifest", &manifest, text)
        }
        AnalysisCommand::Resolve { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let id = resolve_review_pull_request_id(&review, sql, service).await?;
            Output::new("review.analysis.resolve", &id, format!("{}\n", views::sanitize(&id)))
        }
        AnalysisCommand::Page { review, ordinal } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let page = get_review_analysis_page(&review, ordinal, sql, service).await?;
            let text = page
                .files
                .iter()
                .map(|file| views::sanitize(&file.path))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new("review.analysis.page", &page, text)
        }
        AnalysisCommand::Fit { review, unfinished, .. } => match review {
            Some(review) => {
                let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
                let walk = get_review_fit(&review, sql, service).await?;
                let scope = current_review_analysis_scope(&review, sql, service).await?;
                let target = FitTarget::Commits { base: scope.base_oid, head: scope.head_oid };
                let change = repository_scope_path(None)
                    .ok()
                    .and_then(|path| open_change_source(&path, &target).ok());
                let head = change
                    .as_ref()
                    .and_then(|change| change.source.revision(&change.head_oid).ok());
                let read = |path: &str| head.as_ref()?.read_blob_text(path).ok().flatten();
                let mut output = fit_output(&walk, &read)?;
                if head.is_none() {
                    output.text = format!("{FIT_WITHOUT_HEAD}\n{}", output.text);
                }
                Ok(output)
            }
            None => local_fit_output(&repository_scope_path(None)?, unfinished),
        },
        AnalysisCommand::Rank => {
            let ranking = rank_pull_request_inbox(sql, service).await?;
            let text = ranking
                .rows
                .iter()
                .map(|row| {
                    format!("{}\t{}", row.rank_score, views::sanitize(&row.row.pull_request.title))
                })
                .collect::<Vec<_>>()
                .join("\n");
            Output::new("review.analysis.rank", &ranking, text)
        }
        AnalysisCommand::Progress { review, head_oid } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let progress =
                gitvane_core::review_analysis::get_review_precompute_progress_from_source(
                    &review,
                    &head_oid,
                    &app_data_dir,
                    sql,
                    service,
                )
                .await?;
            let text = match &progress {
                Some(value) => format!("{:?}\n", value.phase),
                None => format!("{PROGRESS_UNAVAILABLE}\n"),
            };
            Output::new("review.analysis.progress", &progress, text)
        }
        AnalysisCommand::FileDiff { scope, file_id } => {
            let scope: ReviewAnalysisScope = parse_payload(&scope, INVALID_SCOPE)?;
            let diff = get_review_file_diff_for_review(
                scope,
                file_id,
                app_data_dir,
                sql,
                service,
                repository_scope,
                Arc::new(|| Ok(())),
            )
            .await?;
            let text = match &diff {
                Some(file) => views::diff_patch(std::slice::from_ref(file), true),
                None => DIFF_UNAVAILABLE.to_owned(),
            };
            Output::new("review.analysis.file-diff", &diff, text)
        }
    }
}
