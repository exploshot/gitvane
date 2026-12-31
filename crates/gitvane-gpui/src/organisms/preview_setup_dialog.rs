use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString, div};

use crate::atoms::{
    ButtonKind, ScrollRegion, action_click, button, edit_action, muted_text, press_if, text_action,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_SETUP_BODY_ID, PR_PREVIEW_SETUP_CLOSE_ID, PR_PREVIEW_SETUP_COMPOSE_ID,
    PR_PREVIEW_SETUP_CREATE_ID, PR_PREVIEW_SETUP_FILE_ID, PR_PREVIEW_SETUP_IMAGE_IDS,
    PR_PREVIEW_SETUP_SAVE_ID, PR_PREVIEW_SETUP_SCRIPT_ID, PR_PREVIEW_SETUP_SELECTOR,
    PR_PREVIEW_SETUP_VALUES_ID,
};
use crate::model::{
    PreviewAction, PreviewSetupAction, PreviewSetupForm, PreviewSetupMenu, PreviewSide,
    RepositoryPullRequestsAction,
};
use crate::molecules::{
    DropdownAlign, SelectState, content_layout as layout, label_actions_row, secret_input,
    select_control,
};
use crate::organisms::{RepositoryPullRequestsHandler, modal};
use crate::theme;
use shared_types::preview_services::PreviewPlanValue;
use workspace_runtime::preview_setup::{PreviewSetup, PreviewSetupValue, PreviewValueState};

fn row(
    selector: impl Into<SharedString>,
    label: impl Into<SharedString>,
    about: &'static copy::About,
    control: impl IntoElement,
) -> Div {
    label_actions_row(selector.into(), label, about, [control.into_any_element()])
}

fn start_script_row(
    view: &PreviewSetup,
    state: SelectState,
    send: &crate::atoms::ActionHandler<PreviewSetupAction>,
) -> Div {
    let choose = |script: &str| PreviewSetupAction::ChooseStartScript(script.to_owned());
    let choices = std::iter::once((copy::PREVIEW_SETUP_NO_SCRIPT.to_owned(), choose("")))
        .chain(view.start_scripts.iter().map(|script| (script.clone(), choose(script))))
        .collect();
    let shown = match &view.start_script {
        Some(script) => script.clone(),
        None => copy::PREVIEW_SETUP_NO_SCRIPT.to_owned(),
    };
    let control = select_control(
        PR_PREVIEW_SETUP_SCRIPT_ID,
        shown,
        state,
        |open: bool| PreviewSetupAction::Menu(open.then_some(PreviewSetupMenu::StartScript)),
        choices,
        DropdownAlign::End,
        send,
    );
    row(
        PR_PREVIEW_SETUP_SCRIPT_ID,
        copy::PREVIEW_SETUP_SCRIPT,
        &copy::ABOUT_PREVIEW_START_SCRIPT,
        control,
    )
}

fn value_row(
    form: &PreviewSetupForm,
    value: &PreviewSetupValue,
    send: &crate::atoms::ActionHandler<PreviewSetupAction>,
) -> Div {
    let id = format!("{PR_PREVIEW_SETUP_VALUES_ID}-{}", value.name);
    let control = match value.state {
        PreviewValueState::Missing => {
            let typed = form.typed.get(&value.name).map_or("", PreviewPlanValue::expose);
            let name = value.name.clone();
            let input = text_input(
                SharedString::from(id.clone()),
                typed,
                copy::PREVIEW_SETUP_MISSING,
                edit_action(send, move |text| {
                    PreviewSetupAction::TypeValue(name.clone(), PreviewPlanValue::new(text))
                }),
            );
            div()
                .w(gpui::px(theme::PREVIEW_VALUE_FIELD_WIDTH_PX))
                .child(secret_input(id.clone().into(), typed, input))
                .into_any_element()
        }
        PreviewValueState::Created => muted_text(copy::PREVIEW_SETUP_CREATED).into_any_element(),
        PreviewValueState::Taken => muted_text(copy::PREVIEW_SETUP_TAKEN).into_any_element(),
    };
    row(id, value.name.clone(), &copy::ABOUT_PREVIEW_VALUE, control)
}

fn rows(
    form: &PreviewSetupForm,
    view: &PreviewSetup,
    busy: bool,
    send: &crate::atoms::ActionHandler<PreviewSetupAction>,
) -> Vec<Div> {
    let state =
        |menu: PreviewSetupMenu| SelectState { open: form.menu == Some(menu), enabled: !busy };
    let toggle =
        |menu: PreviewSetupMenu| move |open: bool| PreviewSetupAction::Menu(open.then_some(menu));
    let compose = select_control(
        PR_PREVIEW_SETUP_COMPOSE_ID,
        match &view.compose_file {
            Some(file) => file.clone(),
            None => copy::PREVIEW_SETUP_MISSING.to_owned(),
        },
        state(PreviewSetupMenu::Compose),
        toggle(PreviewSetupMenu::Compose),
        view.compose_files
            .iter()
            .map(|file| (file.clone(), PreviewSetupAction::ChooseCompose(file.clone())))
            .collect(),
        DropdownAlign::End,
        send,
    );
    let mut rows = vec![row(
        PR_PREVIEW_SETUP_COMPOSE_ID,
        copy::PREVIEW_SETUP_COMPOSE,
        &copy::ABOUT_PREVIEW_COMPOSE,
        compose,
    )];
    for (index, (image, id)) in view.images.iter().zip(PR_PREVIEW_SETUP_IMAGE_IDS).enumerate() {
        let choose = |dockerfile: &str| {
            PreviewSetupAction::ChooseDockerfile(image.image.clone(), dockerfile.to_owned())
        };
        let choices = std::iter::once((copy::PREVIEW_SETUP_REGISTRY.to_owned(), choose("")))
            .chain(view.dockerfiles.iter().map(|file| (file.clone(), choose(file))))
            .collect();
        let shown = match &image.dockerfile {
            Some(dockerfile) => dockerfile.clone(),
            None => copy::PREVIEW_SETUP_REGISTRY.to_owned(),
        };
        let control = select_control(
            id,
            shown,
            state(PreviewSetupMenu::Image(index)),
            toggle(PreviewSetupMenu::Image(index)),
            choices,
            DropdownAlign::End,
            send,
        );
        rows.push(row(
            id,
            format!("{} {}", copy::PREVIEW_SETUP_DOCKERFILE, image.image),
            &copy::ABOUT_PREVIEW_DOCKERFILE,
            layout::inline(layout::NORMAL)
                .children(
                    image
                        .found_in
                        .as_ref()
                        .map(|file| muted_text(format!("{} {file}", copy::PREVIEW_SETUP_FOUND_IN))),
                )
                .child(control),
        ));
    }
    if view.compose_file.is_some() {
        rows.push(start_script_row(view, state(PreviewSetupMenu::StartScript), send));
    }
    rows.extend(view.values.iter().map(|value| value_row(form, value, send)));
    let creatable = view
        .values
        .iter()
        .any(|value| value.creatable && value.state == PreviewValueState::Missing);
    let buttons = layout::inline(layout::NORMAL)
        .child(text_action(
            PR_PREVIEW_SETUP_CREATE_ID,
            copy::PREVIEW_SETUP_CREATE,
            press_if(creatable && !busy, action_click(send, PreviewSetupAction::CreateValues)),
        ))
        .child(text_action(
            PR_PREVIEW_SETUP_FILE_ID,
            copy::PREVIEW_SETUP_TAKE_FILE,
            press_if(
                !view.values.is_empty() && !busy,
                action_click(send, PreviewSetupAction::TakeFile),
            ),
        ));
    rows.push(row(
        PR_PREVIEW_SETUP_VALUES_ID,
        copy::PREVIEW_SETUP_VALUES,
        &copy::ABOUT_PREVIEW_VALUES,
        buttons,
    ));
    rows
}

pub fn preview_setup_dialog(
    form: &PreviewSetupForm,
    busy: bool,
    side: PreviewSide,
    focus: &FocusHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    let outer = on_action.clone();
    let send: crate::atoms::ActionHandler<PreviewSetupAction> =
        std::rc::Rc::new(move |action, cx| {
            let action = PreviewAction::Setup(action);
            outer(RepositoryPullRequestsAction::Preview(side, action), cx)
        });
    let content = form.view.as_ref().map(|view| rows(form, view, busy, &send));
    modal(PR_PREVIEW_SETUP_SELECTOR, focus)
        .size(theme::FORM_DIALOG_WIDTH_PX, theme::RELEASE_DIALOG_HEIGHT_PX)
        .title(copy::PREVIEW_SETUP)
        .body(
            div().flex_1().min_h_0().child(
                layout::column(layout::COMPACT)
                    .p_3()
                    .h_full()
                    .children(content.into_iter().flatten())
                    .child(muted_text(copy::PREVIEW_SETUP_NOTICE))
                    .scroll_y(PR_PREVIEW_SETUP_BODY_ID),
            ),
        )
        .cancel(
            &send,
            [PR_PREVIEW_SETUP_CLOSE_ID, copy::CANCEL],
            PreviewSetupAction::Close,
            button(
                ButtonKind::Primary,
                PR_PREVIEW_SETUP_SAVE_ID,
                copy::PREVIEW_CONFIGURE_SAVE,
                press_if(
                    form.view.is_some() && !busy,
                    action_click(&send, PreviewSetupAction::Save),
                ),
            ),
        )
        .show()
}
