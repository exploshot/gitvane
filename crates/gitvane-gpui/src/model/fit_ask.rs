use std::rc::Rc;

use gitvane_core::fit_suggestions::PreparedFitRequest;
use shared_types::StoredFitSuggestions;
use tokio::sync::watch;

use crate::model::AskFlow;

#[derive(Default)]
pub struct FitAsk {
    pub alive: Rc<()>,
    pub head_oid: String,
    pub flow: AskFlow,
    pub prepared: Option<PreparedFitRequest>,
    pub cancel: Option<watch::Sender<bool>>,
    pub answered: Option<StoredFitSuggestions>,
}

impl FitAsk {
    pub fn new(head_oid: String) -> Self {
        Self {
            alive: Rc::default(),
            head_oid,
            flow: AskFlow::default(),
            prepared: None,
            cancel: None,
            answered: None,
        }
    }
}

impl Drop for FitAsk {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.send_replace(true);
        }
    }
}
