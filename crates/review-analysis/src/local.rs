use std::collections::{BTreeMap, HashMap};

use git_engine::{RevisionBlobSource, exact_tree_to_tree_review_evidence};
use shared_errors::{Result, ReviewOrderRuleSource};
use shared_types::provider::ProviderKind;
use shared_types::{
    ReviewAnalysisInventory, ReviewAnalysisPage, ReviewAnalysisScope, ReviewInventoryCompleteness,
    ReviewInventoryFile, ReviewOrderRuleTable,
};

use crate::reconciliation::local_line_coverage;
use crate::{
    ReviewAnalysisCallbacks, ReviewHotspotInput, ReviewOrderRuleInput,
    analyze_pull_request_with_rules_and_hotspots, evidence_current_path, evidence_previous_path,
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

pub fn analyze_local_changes(
    repo_path: &str,
    base_oid: &str,
    head_oid: &str,
) -> Result<LocalAnalysis> {
    let mut found = LocalAnalysis {
        base_oid: base_oid.to_owned(),
        head_oid: head_oid.to_owned(),
        ..LocalAnalysis::default()
    };
    let evidence = exact_tree_to_tree_review_evidence(repo_path, base_oid, head_oid)?;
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
    analyze_pull_request_with_rules_and_hotspots(
        repo_path,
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
    let source = RevisionBlobSource::open(repo_path)?;
    let head = source.revision(head_oid)?;
    for file in &inventory.files {
        if let Some(text) = head.read_blob_text(&file.path)? {
            found.texts.insert(file.path.clone(), text);
        }
    }
    Ok(found)
}
