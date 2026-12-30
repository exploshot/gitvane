use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
mod centre;
mod common;
mod land;
mod plan;
mod rail;
mod sections;
mod side;
mod table;

use gpui::prelude::*;

use gpui::{AnyElement, Deferred, Div, FocusHandle, SharedString, Stateful, div, px, rgb};

use self::centre::centre_column;
use self::common::loading_body;
use self::land::LandDialogHost;
pub use self::plan::PlanHandler;
use self::plan::stack_plan_surface;
use self::rail::stack_rail;
use self::side::side_body;
use crate::atoms::{
    ActionHandler, ButtonKind, FocusWire, RunOpen, action_click, muted_text, secondary_button,
    section_title, split_gutter,
};
use crate::copy;
use crate::element_ids::{
    STACK_CONFIRMATION, STACK_FORM_CANCEL_ID, STACK_FORM_SELECTOR, STACK_FORM_SUBMIT_ID,
    STACK_PANEL_SELECTOR, STACK_UNAVAILABLE_SELECTOR,
};
use crate::model::{
    AgentMarks, ConsequenceView, ManagementConfirmation, SplitLayout, StackAction, StackBody,
    StackPlanView,
};
use crate::molecules::{DismissHandler, IssueHover, TitleLinks, empty_state};
use crate::organisms::SidebarKeyHandler;
use crate::organisms::{IntentAction, inspector_panel, labelled_confirmation};
use crate::theme;

pub type StackHandler = ActionHandler<StackAction>;

pub struct StackFormView {
    pub subject: Option<String>,
    pub input: Div,
}

pub struct StackPlanSurface {
    pub view: StackPlanView,
    pub on_action: PlanHandler,
}

pub struct StackTree {
    pub handle: FocusHandle,
    pub on_key: SidebarKeyHandler,
}

pub struct StackCards<'a> {
    pub on_hover: IssueHover,
    pub links: TitleLinks,
    pub on_dismiss: DismissHandler,
    pub focus: FocusWire<'a>,
}

impl StackCards<'_> {
    fn row_focus(&self, row_id: &str) -> FocusHandle {
        let (ring, cx) = self.focus;
        ring.handle(&SharedString::from(row_id.to_owned()), cx).tab_stop(false)
    }
}

pub struct StackMarks<'a> {
    pub marks: &'a AgentMarks,
    pub open_run: RunOpen,
}

pub struct StackSide<'a> {
    pub marks: StackMarks<'a>,
    pub tree: StackTree,
    pub cards: StackCards<'a>,
    pub card_host: Option<Deferred>,
    pub layout: &'a SplitLayout,
    pub on_intent: IntentAction,
    pub handle: Option<Stateful<Div>>,
    pub pull_request: Option<AnyElement>,
}

fn body_content(
    body: &StackBody,
    draft: bool,
    plan: Option<StackPlanSurface>,
    side: StackSide<'_>,
    on_action: &StackHandler,
) -> Div {
    match body {
        StackBody::Idle => loading_body(),
        StackBody::Unavailable(_) => div().child(empty_state(
            copy::STACK_EMPTY_TITLE,
            Some(copy::STACK_REPOSITORY_UNAVAILABLE),
            STACK_UNAVAILABLE_SELECTOR,
        )),
        StackBody::Sections(sections) => {
            let main = match plan {
                Some(plan) => stack_plan_surface(plan.view, &plan.on_action).into_any_element(),
                None => layout::row(px(theme::SPACE_12_PX))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(stack_rail(sections, draft, &side.cards, on_action))
                    .child(centre_column(sections, &side.tree, &side.cards, &side.marks, on_action))
                    .children(side.card_host)
                    .into_any_element(),
            };
            div().flex().flex_1().min_h_0().child(main).child(split_gutter(side.handle)).child(
                inspector_panel(
                    side.layout,
                    match sections.inspector {
                        Some(_) => copy::STACK_DETAILS_TITLE,
                        None => copy::STACK_OPERATIONS_AND_RESTORE,
                    },
                    &side.on_intent,
                    side_body(sections, side.pull_request, &side.cards.links, on_action)
                        .into_any_element(),
                ),
            )
        }
    }
}

fn stack_form(view: StackFormView, on_action: &StackHandler) -> Div {
    let StackFormView { subject, input } = view;
    layout::column(layout::NORMAL)
        .debug_selector(|| STACK_FORM_SELECTOR.to_owned())
        .child(section_title(copy::STACK_ACTION_RENAME))
        .children(subject.map(muted_text))
        .child(
            layout::inline(layout::NORMAL)
                .child(div().flex_1().child(input))
                .child(secondary_button(
                    STACK_FORM_SUBMIT_ID,
                    copy::STACK_FORM_SAVE_NAME,
                    action_click(on_action, StackAction::Rename),
                ))
                .child(secondary_button(
                    STACK_FORM_CANCEL_ID,
                    copy::CANCEL,
                    action_click(on_action, StackAction::CloseForm),
                )),
        )
}

pub fn stack_panel(
    body: &StackBody,
    form: Option<StackFormView>,
    plan: Option<StackPlanSurface>,
    draft: bool,
    confirmation: Option<(ManagementConfirmation, &'static str)>,
    side: StackSide<'_>,
    on_action: &StackHandler,
) -> Div {
    layout::column(layout::NORMAL)
        .debug_selector(|| STACK_PANEL_SELECTOR.to_owned())
        .flex_1()
        .min_h_0()
        .px(px(theme::SPACE_16_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(LandDialogHost {
            dialog: match body {
                StackBody::Sections(sections) => sections.land_dialog.clone(),
                StackBody::Idle | StackBody::Unavailable(_) => None,
            },
            on_action: std::rc::Rc::clone(on_action),
        })
        .children(form.map(|view| stack_form(view, on_action)))
        .children(confirmation.map(|(text, cancel_label)| {
            modal_around(labelled_confirmation(
                STACK_CONFIRMATION,
                &text,
                &ConsequenceView::none(),
                (ButtonKind::Secondary, cancel_label, None),
                true,
                Box::new(action_click(on_action, StackAction::Confirm)),
                Box::new(action_click(on_action, StackAction::Cancel)),
            ))
            .show()
        }))
        .child(body_content(body, draft, plan, side, on_action))
}
