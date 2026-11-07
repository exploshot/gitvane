use gpui::prelude::*;
use gpui::{Div, div};

use crate::element_ids::PULL_REQUEST_CARD_SLOT_SELECTOR;

pub fn pull_request_card_slot() -> Div {
    div().debug_selector(|| PULL_REQUEST_CARD_SLOT_SELECTOR.to_owned())
}
