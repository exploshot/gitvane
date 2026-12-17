use std::rc::Rc;

use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{Before, BlameCommit, BlameModel, CommitCard, InspectionRequest};
use gitvane_gpui::views::{BlameCardParts, BlameHost};
use gpui::{App, Context, Entity, TestAppContext};
use shared_types::FileBlame;

const PATH: &str = "a.rs";

struct Host {
    model: BlameModel,
    card: CommitCard,
    messages: Entity<MessageCentre>,
    started: Vec<InspectionRequest>,
}

impl BlameHost for Host {
    fn blame_model(&self) -> &BlameModel {
        &self.model
    }
    fn blame_model_mut(&mut self) -> &mut BlameModel {
        &mut self.model
    }
    fn blame_card(&self) -> &CommitCard {
        &self.card
    }
    fn blame_card_mut(&mut self) -> &mut CommitCard {
        &mut self.card
    }
    fn blame_messages(&self) -> &Entity<MessageCentre> {
        &self.messages
    }
    fn start_blame(&mut self, request: InspectionRequest, _: &mut Context<Self>) {
        self.started.push(request);
    }
    fn blame_card_parts(&self, _: &BlameCommit, _: &mut Context<Self>) -> BlameCardParts<'_> {
        BlameCardParts::without_issues(None, Rc::new(|_: &str, _: &mut App| {}))
    }
}

fn at(revision: &str) -> Option<Before> {
    Some(Before { revision: revision.to_owned(), path: PATH.to_owned() })
}

#[test]
fn a_head_change_restarts_blame_and_the_superseded_load_is_ignored() {
    let mut cx = TestAppContext::single();
    let messages = cx.new(|_| MessageCentre::new());
    let host = cx.new(|_| Host {
        model: BlameModel::default(),
        card: CommitCard::default(),
        messages,
        started: Vec::new(),
    });
    host.update(&mut cx, |host, cx| {
        host.flip_blame(at("old"), cx);
        host.reload_blame(at("old"), cx);
        host.reload_blame(at("new"), cx);
        let stale = host.started[0].generation;
        let late =
            FileBlame { revision: "old".to_owned(), path: PATH.to_owned(), lines: Vec::new() };
        host.apply_blame(stale, Ok(late), cx);
        assert_eq!(host.started.len(), 2);
        assert!(host.model.targets(PATH, "new"));
        assert!(!host.model.ready());
    });
}
