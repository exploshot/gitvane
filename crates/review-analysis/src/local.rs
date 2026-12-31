use std::collections::{BTreeMap, HashMap};

use git_engine::{ChangeSource, open_change_source};
use shared_errors::{Result, ReviewOrderRuleSource};
use shared_types::provider::ProviderKind;
use shared_types::{
    FitTarget, LocalChange, ReviewAnalysisInventory, ReviewAnalysisPage, ReviewAnalysisScope,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewOrderRuleTable,
};

use crate::reconciliation::local_line_coverage;
use crate::{
    ReviewAnalysisCallbacks, ReviewHotspotInput, ReviewOrderRuleInput, analyze_source,
    evidence_current_path, evidence_previous_path,
};

const LOCAL_SCOPE: &str = "local";
const HOTSPOTS_UNREAD: &str = "history is not read for local changes";

#[derive(Debug, Clone, Default)]
pub struct LocalAnalysis {
    pub base_oid: String,
    pub head_oid: String,
    pub pages: Vec<ReviewAnalysisPage>,
    pub texts: HashMap<String, String>,
}

pub fn analyze_local_changes(repo_path: &str, change: LocalChange) -> Result<LocalAnalysis> {
    let ChangeSource { source, base_oid, head_oid } =
        open_change_source(repo_path, &FitTarget::Local(change))?;
    let (base_oid, head_oid) = (base_oid.as_str(), head_oid.as_str());
    let mut found = LocalAnalysis {
        base_oid: base_oid.to_owned(),
        head_oid: head_oid.to_owned(),
        ..LocalAnalysis::default()
    };
    let evidence = source.review_evidence(base_oid, head_oid)?;
    if evidence.is_empty() {
        return Ok(found);
    }
    let files = evidence
        .iter()
        .enumerate()
        .map(|(index, file)| {
            Ok(ReviewInventoryFile {
                id: format!("{LOCAL_SCOPE}-{index}"),
                path: evidence_current_path(file)?.to_owned(),
                previous_path: evidence_previous_path(file)?,
                line_coverage: local_line_coverage(file),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let inventory = ReviewAnalysisInventory {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: LOCAL_SCOPE.to_owned(),
            provider_repository_id: LOCAL_SCOPE.to_owned(),
            pull_request_id: LOCAL_SCOPE.to_owned(),
            base_oid: base_oid.to_owned(),
            head_oid: head_oid.to_owned(),
        },
        completeness: ReviewInventoryCompleteness::Complete,
        files,
    };
    let mut pages = BTreeMap::new();
    analyze_source(
        &source,
        &inventory,
        ReviewOrderRuleInput {
            table: &ReviewOrderRuleTable::default(),
            source: &ReviewOrderRuleSource::Global,
        },
        &ReviewHotspotInput::Unavailable { reason: HOTSPOTS_UNREAD.to_owned() },
        evidence,
        ReviewAnalysisCallbacks {
            progress: &mut |_, _, _, _| Ok(()),
            begin: &mut |_| Ok(LOCAL_SCOPE.to_owned()),
            publish: &mut |published| {
                pages.extend(published.into_iter().map(|page| (page.ordinal, page)));
                Ok(())
            },
        },
    )?;
    found.pages = pages.into_values().collect();
    let head = source.revision(head_oid)?;
    for file in &inventory.files {
        if let Some(text) = head.read_blob_text(&file.path)? {
            found.texts.insert(file.path.clone(), text);
        }
    }
    Ok(found)
}
