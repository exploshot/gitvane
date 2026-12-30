use gpui::Div;

use crate::atoms::ActionHandler;
use crate::copy;
use crate::molecules::{SelectState, select_row};

pub fn branch_select<A: Clone + 'static>(
    selector: &'static str,
    label: &'static str,
    chosen: Option<&str>,
    branches: &[String],
    open: bool,
    (set_open, pick): (impl Fn(bool) -> A, impl Fn(String) -> A),
    on_action: &ActionHandler<A>,
) -> Div {
    let value = match chosen {
        Some(branch) => branch,
        None => copy::AGENT_TASK_BASE_BRANCH_DETACHED,
    };
    select_row(
        selector,
        label,
        value.to_owned(),
        SelectState { open, enabled: !branches.is_empty() },
        set_open,
        branches.iter().map(|branch| (branch.clone(), pick(branch.clone()))).collect(),
        on_action,
    )
}
