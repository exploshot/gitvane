use std::path::Path;

use gpui::Div;
use gpui::prelude::*;

use crate::atoms::ClickHandler;
use crate::copy;
use crate::element_ids::{PR_LOCAL_EMPTY_SELECTOR, PR_LOCAL_ROW_PREFIX, prefixed_id};
use crate::model::{LocalPullRequestGroup, PrListSort};
use crate::molecules::{empty_state, group_heading, local_pull_request_row};
use gpui_base::v_flex;

pub fn local_pull_requests_list(
    groups: &[LocalPullRequestGroup],
    sort: PrListSort,
    on_open: &dyn Fn(&Path, &str) -> ClickHandler,
) -> Div {
    if groups.iter().all(|group| group.rows.is_empty()) {
        return empty_state(copy::PR_LOCAL_EMPTY, None, PR_LOCAL_EMPTY_SELECTOR).px_2();
    }
    v_flex().gap_1().children(
        groups.iter().enumerate().filter(|(_, group)| !group.rows.is_empty()).map(
            |(position, group)| {
                v_flex().child(group_heading(&group.label, None)).children(
                    group.sorted(sort).into_iter().map(|row| {
                        let id =
                            prefixed_id(PR_LOCAL_ROW_PREFIX, &format!("{position}-{}", row.id));
                        local_pull_request_row(id, row, None, Some(on_open(&group.path, &row.id)))
                    }),
                )
            },
        ),
    )
}
