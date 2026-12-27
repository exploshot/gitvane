use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString, div};
use workspace_runtime::repository_instructions::{
    RepositoryInstructions, RepositoryRule, RepositorySkill, SwitchState,
};

use super::discard_confirmation::discard_confirmation;
use super::modal_overlay::{FormDialog, form_dialog, scrim_modal};
use super::repository_servers::{server_confirm, server_dialog, server_group};
use crate::atoms::{
    ActionHandler, action_click, action_press, edit_action, info_hint, mono_text, muted_text,
    press, secondary_button, section_title, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    INSTRUCTION_REMOVE_CONFIRMATION, RULE_ADD_ID, RULE_CANCEL_ID, RULE_DIALOG_SELECTOR,
    RULE_FIELD_ABOUT_ID, RULE_INPUT_ID, RULE_SAVE_ID, RULES_ABOUT_ID, RULES_EMPTY_SELECTOR,
    SKILL_CLOSE_ID, SKILL_DIALOG_SELECTOR, SKILL_SWITCH_ID, SKILLS_ABOUT_ID, SKILLS_EMPTY_SELECTOR,
    rule_entry_id, skill_entry_id,
};
use crate::model::{Removal, RepositoryRulesModel, RuleEditor, RulesAction};
use crate::molecules::content_layout as layout;
use crate::molecules::{empty_state, explained_group, settings_groups};
use crate::theme;

pub type RulesHandler = ActionHandler<RulesAction>;

pub(super) fn entry_row(
    name: &str,
    hint_title: &'static str,
    detail: SharedString,
    about: (String, &'static [&'static str]),
    controls: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    let title = SharedString::from(name.to_owned());
    let (hint_id, paragraphs) = about;
    let heading = layout::inline(layout::COMPACT)
        .child(section_title(title).min_w_0().truncate())
        .child(info_hint(hint_id, hint_title, paragraphs));
    layout::inline(layout::LOOSE)
        .justify_between()
        .py_2()
        .child(layout::column(layout::COMPACT).min_w_0().child(heading).child(muted_text(detail)))
        .child(layout::inline(layout::NORMAL).flex_shrink_0().children(controls))
        .into_any_element()
}

fn rule_row(rule: &RepositoryRule, on_action: &RulesHandler) -> AnyElement {
    let id = |part: &str| SharedString::from(rule_entry_id(&rule.id, part));
    let switch = RulesAction::SwitchRule(rule.id.clone(), !rule.enabled);
    entry_row(
        &rule.value,
        copy::RULE_FIELD,
        copy::RULE_SOURCE.into(),
        (rule_entry_id(&rule.id, "about"), copy::RULE_SWITCH_ABOUT),
        [
            toggle(id("switch"), rule.enabled, press(action_click(on_action, switch)))
                .into_any_element(),
            text_action(
                id("edit"),
                copy::RULE_EDIT,
                action_press(on_action, RulesAction::Edit(rule.id.clone())),
            )
            .into_any_element(),
            text_action(
                id("remove"),
                copy::RULE_REMOVE,
                action_press(on_action, RulesAction::Remove(Removal::Rule(rule.id.clone()))),
            )
            .into_any_element(),
        ],
    )
}

fn skill_detail(skill: &RepositorySkill) -> SharedString {
    let note = match skill.state {
        SwitchState::Changed => Some(copy::SKILL_CHANGED),
        SwitchState::Missing => Some(copy::SKILL_MISSING),
        SwitchState::Refused => Some(copy::SKILL_REFUSED),
        SwitchState::On | SwitchState::Off => None,
    };
    let lines = [note.map(str::to_owned), skill.path.clone(), Some(skill.summary.clone())];
    let shown: Vec<String> = lines.into_iter().flatten().filter(|line| !line.is_empty()).collect();
    shown.join(copy::DOT_SEPARATOR).into()
}

fn skill_row(skill: &RepositorySkill, on_action: &RulesHandler) -> AnyElement {
    let id = |part: &str| SharedString::from(skill_entry_id(&skill.id, part));
    let on = skill.state == SwitchState::On;
    let switchable = skill.state != SwitchState::Refused;
    let kept = skill.state == SwitchState::Missing;
    let switch = if on || kept {
        RulesAction::SwitchSkill(skill.id.clone(), false)
    } else {
        RulesAction::View(skill.id.clone())
    };
    let view = skill.digest.is_some().then(|| {
        text_action(
            id("view"),
            copy::SKILL_VIEW,
            action_press(on_action, RulesAction::View(skill.id.clone())),
        )
        .into_any_element()
    });
    let control = switchable.then(|| {
        toggle(id("switch"), on || kept, press(action_click(on_action, switch))).into_any_element()
    });
    entry_row(
        &skill.id,
        copy::SKILLS_GROUP,
        skill_detail(skill),
        (skill_entry_id(&skill.id, "about"), copy::SKILL_SWITCH_ABOUT),
        control.into_iter().chain(view),
    )
}

pub(super) fn about(
    id: &'static str,
    title: &'static str,
    text: &'static [&'static str],
) -> Option<AnyElement> {
    Some(info_hint(id, title, text).into_any_element())
}

pub(super) fn listed(
    rows: Vec<AnyElement>,
    empty: &'static str,
    selector: &'static str,
) -> Vec<AnyElement> {
    if rows.is_empty() { vec![empty_state(empty, None, selector).into_any_element()] } else { rows }
}

fn groups(instructions: &RepositoryInstructions, on_action: &RulesHandler) -> [Div; 3] {
    let add =
        secondary_button(RULE_ADD_ID, copy::RULE_ADD, action_click(on_action, RulesAction::Add));
    let rules = instructions.rules.iter().map(|rule| rule_row(rule, on_action)).collect();
    let skills = instructions.skills.iter().map(|skill| skill_row(skill, on_action)).collect();
    [
        explained_group(
            copy::RULES_GROUP,
            about(RULES_ABOUT_ID, copy::RULES_GROUP, copy::RULES_ABOUT),
            Some(copy::RULES_LINE.into()),
            Some(add.into_any_element()),
            listed(rules, copy::RULES_EMPTY, RULES_EMPTY_SELECTOR),
        ),
        explained_group(
            copy::SKILLS_GROUP,
            about(SKILLS_ABOUT_ID, copy::SKILLS_GROUP, copy::SKILLS_ABOUT),
            Some(copy::SKILLS_LINE.into()),
            None,
            listed(skills, copy::SKILLS_EMPTY, SKILLS_EMPTY_SELECTOR),
        ),
        server_group(&instructions.servers, on_action),
    ]
}

fn rule_dialog(editor: &RuleEditor, focus: &FocusHandle, on_action: &RulesHandler) -> AnyElement {
    let input = text_input(
        RULE_INPUT_ID,
        &editor.text,
        copy::RULE_PLACEHOLDER,
        edit_action(on_action, RulesAction::Type),
    )
    .on_enter_action(on_action, RulesAction::Save)
    .autofocus(true);
    let label = layout::inline(layout::COMPACT)
        .child(section_title(copy::RULE_FIELD))
        .child(info_hint(RULE_FIELD_ABOUT_ID, copy::RULE_FIELD, copy::RULE_FIELD_ABOUT));
    form_dialog(
        FormDialog {
            selector: RULE_DIALOG_SELECTOR,
            title: if editor.id.is_some() { copy::RULE_EDIT_TITLE } else { copy::RULE_NEW_TITLE },
            body: layout::column(layout::COMPACT).child(label).child(input),
            submit: secondary_button(
                RULE_SAVE_ID,
                copy::RULE_SAVE,
                action_click(on_action, RulesAction::Save),
            ),
            cancel: secondary_button(
                RULE_CANCEL_ID,
                copy::CANCEL,
                action_click(on_action, RulesAction::Dismiss),
            ),
        },
        focus,
        on_action,
        RulesAction::Dismiss,
    )
}

fn skill_dialog(
    skill: &RepositorySkill,
    focus: &FocusHandle,
    on_action: &RulesHandler,
) -> AnyElement {
    let on = skill.state == SwitchState::On;
    let label = if on { copy::SKILL_SWITCH_OFF } else { copy::SKILL_SWITCH_ON };
    let lines = skill.content.lines().map(|line| mono_text(line.to_owned(), theme::palette().text));
    form_dialog(
        FormDialog {
            selector: SKILL_DIALOG_SELECTOR,
            title: copy::SKILLS_GROUP,
            body: div()
                .flex()
                .flex_col()
                .children(skill.path.clone().map(muted_text))
                .children(lines),
            submit: secondary_button(
                SKILL_SWITCH_ID,
                label,
                action_click(on_action, RulesAction::SwitchSkill(skill.id.clone(), !on)),
            ),
            cancel: secondary_button(
                SKILL_CLOSE_ID,
                copy::SKILL_CLOSE,
                action_click(on_action, RulesAction::Dismiss),
            ),
        },
        focus,
        on_action,
        RulesAction::Dismiss,
    )
}

fn removal_dialog(
    model: &RepositoryRulesModel,
    removal: &Removal,
    on_action: &RulesHandler,
) -> Option<AnyElement> {
    let (title, subject) = match removal {
        Removal::Rule(id) => {
            let rules = &model.instructions()?.rules;
            let rule = rules.iter().find(|rule| &rule.id == id)?;
            (copy::RULE_REMOVE_TITLE, rule.value.clone())
        }
        Removal::Server(name) => (copy::SERVER_REMOVE_TITLE, name.clone()),
    };
    let card = discard_confirmation(
        INSTRUCTION_REMOVE_CONFIRMATION,
        title,
        &subject,
        copy::REMOVE_WARNING,
        copy::REMOVE_CONFIRM,
        Box::new(action_click(on_action, RulesAction::ConfirmRemove)),
        Box::new(action_click(on_action, RulesAction::Dismiss)),
    );
    Some(scrim_modal(div().child(card)))
}

pub fn repository_rules_groups(
    model: &RepositoryRulesModel,
    focus: &FocusHandle,
    on_action: &RulesHandler,
) -> Option<Div> {
    let instructions = model.instructions()?;
    let dialog = model
        .removing()
        .and_then(|removal| removal_dialog(model, removal, on_action))
        .or_else(|| model.editor().map(|editor| rule_dialog(editor, focus, on_action)))
        .or_else(|| model.server_editor().map(|editor| server_dialog(editor, focus, on_action)))
        .or_else(|| model.viewed_skill().map(|skill| skill_dialog(skill, focus, on_action)))
        .or_else(|| model.viewed_server().map(|server| server_confirm(server, focus, on_action)));
    let groups = groups(instructions, on_action).into_iter().map(IntoElement::into_any_element);
    Some(settings_groups(groups).children(dialog))
}
