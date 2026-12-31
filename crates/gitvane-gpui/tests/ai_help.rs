use std::cell::RefCell;
use std::rc::Rc;

use gitvane_core::ai_help::{
    AiHelpConsentClone, AiHelpConsentRecord, AiHelpConsents, AiHelpTestAnswer, AiHelpTestReport,
    LocalAiHelpProblem, UnreadableAiHelpConsent,
};
use gitvane_gpui::atoms::ActionHandler;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    AI_HELP_ADDRESS_ID, AI_HELP_FIND_ID, AI_HELP_SAVE_ID, AI_HELP_SERVICE_MENU_ID,
    AI_HELP_SHARED_MODEL_ID, AI_HELP_SHARED_MODEL_MENU_ID, ai_help_consent_revoke_id,
    select_trigger_selector,
};
use gitvane_gpui::model::{AiHelpAction, AiHelpForm, AiHelpLoad, AiHelpServiceChoice};
use gitvane_gpui::organisms::{
    AiHelpView, ai_help_consent_revoke, ai_help_save_row, ai_help_section,
};
use gpui::prelude::*;
use gpui::{Context, Element, TestAppContext, Window, accesskit, div, px};
use shared_types::account_registry::AccountProfile;
use shared_types::ai_help::AiHelpConsentScope;

use crate::click_support::click;
use crate::support;

const AI_HELP_HOST_WIDTH_PX: f32 = 640.0;

struct AiHelpHost {
    form: AiHelpForm,
    consents: AiHelpConsents,
    dirty: bool,
    load: AiHelpLoad,
    discovered_models: Vec<String>,
    actions: Rc<RefCell<Vec<AiHelpAction>>>,
}

impl AiHelpHost {
    fn new(form: AiHelpForm, dirty: bool) -> (Self, Rc<RefCell<Vec<AiHelpAction>>>) {
        let actions = Rc::new(RefCell::new(Vec::new()));
        (
            Self {
                form,
                consents: AiHelpConsents::default(),
                dirty,
                load: AiHelpLoad::Loaded,
                discovered_models: Vec::new(),
                actions: Rc::clone(&actions),
            },
            actions,
        )
    }
}

fn consent(model: &str, granted: bool) -> AiHelpConsentRecord {
    AiHelpConsentRecord {
        id: model.to_owned(),
        repository_directory: "/code/project".to_owned(),
        address: "https://api.example.test/v1".to_owned(),
        model: model.to_owned(),
        account_label: Some("work".to_owned()),
        set_at_ms: 1,
        granted,
        scope: AiHelpConsentScope::StagedChanges,
        made_for: AiHelpConsentClone::Current,
    }
}

impl Render for AiHelpHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let actions = Rc::clone(&self.actions);
        let on_action: ActionHandler<AiHelpAction> =
            Rc::new(move |action, _cx| actions.borrow_mut().push(action));
        let view = AiHelpView {
            meaning: None,
            meaning_busy: false,
            meaning_models: &[],
            meaning_menu: false,
            form: &self.form,
            accounts: &[] as &[AccountProfile],
            load: self.load,
            problem: None,
            discovered_models: &self.discovered_models,
            finding: false,
            testing: false,
            test_line: None,
            test_failed: false,
            consents: Some(&self.consents),
            dirty: self.dirty,
        };
        div()
            .w(px(AI_HELP_HOST_WIDTH_PX))
            .child(ai_help_section(&view, &on_action))
            .children(ai_help_save_row(&view, &on_action))
    }
}

#[test]
fn the_address_field_is_hidden_while_ai_help_is_off() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, _actions) = AiHelpHost::new(AiHelpForm::default(), false);
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);
    assert!(
        support::bounds(window, AI_HELP_ADDRESS_ID.to_owned()).is_none(),
        "address field should be hidden while AI help is off"
    );
}

#[test]
fn the_address_and_model_fields_render_once_a_local_service_is_chosen() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    let (host, _actions) = AiHelpHost::new(form, false);
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);

    let address = support::bounds(window, AI_HELP_ADDRESS_ID.to_owned())
        .expect("address field should render once Local is chosen");
    let model = support::bounds(window, AI_HELP_SHARED_MODEL_ID.to_owned())
        .expect("a shared model field should render once Local is chosen");
    assert!(address.origin.x >= px(0.) && address.right() <= px(AI_HELP_HOST_WIDTH_PX));
    assert!(model.origin.x >= px(0.) && model.right() <= px(AI_HELP_HOST_WIDTH_PX));
}

#[test]
fn clicking_find_dispatches_the_find_action() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    let (host, actions) = AiHelpHost::new(form, false);
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);

    click(window, AI_HELP_FIND_ID.to_owned());

    assert_eq!(actions.borrow().as_slice(), &[AiHelpAction::Find]);
}

#[test]
fn the_save_button_does_not_dispatch_while_the_form_is_unchanged() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, actions) = AiHelpHost::new(AiHelpForm::default(), false);
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);

    click(window, AI_HELP_SAVE_ID.to_owned());

    assert!(actions.borrow().is_empty(), "save should not dispatch while the form is unchanged");
}

#[test]
fn the_save_button_dispatches_save_once_the_form_is_dirty() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, actions) = AiHelpHost::new(AiHelpForm::default(), true);
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);

    click(window, AI_HELP_SAVE_ID.to_owned());

    assert_eq!(actions.borrow().as_slice(), &[AiHelpAction::Save]);
}

#[test]
fn clicking_revoke_dispatches_begin_revoke_for_readable_and_unreadable_choices() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (mut host, actions) = AiHelpHost::new(AiHelpForm::default(), false);
    let allowed = consent("model-a", true);
    let mut declined = consent("model-b", false);
    declined.made_for = AiHelpConsentClone::Earlier;
    let unreadable = |id: &str, directory: Option<&str>| UnreadableAiHelpConsent {
        id: id.to_owned(),
        repository_directory: directory.map(str::to_owned),
        reason: "newer version".to_owned(),
    };
    host.consents = AiHelpConsents {
        readable: vec![allowed, declined],
        unreadable: vec![unreadable("known", Some("/code/newer")), unreadable("unknown", None)],
    };
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);

    let expected = [
        (
            "model-b",
            "/code/project (https://api.example.test/v1, model-b, work (commit messages from staged changes))",
        ),
        (
            "model-a",
            "/code/project (https://api.example.test/v1, model-a, work (commit messages from staged changes))",
        ),
        ("known", "/code/newer"),
        ("unknown", "Folder not known"),
    ];
    for (id, _) in expected {
        click(window, ai_help_consent_revoke_id(id).to_string());
    }

    assert_eq!(
        actions.borrow().as_slice(),
        expected.map(|(id, subject)| AiHelpAction::BeginRevoke {
            id: id.to_owned(),
            subject: subject.to_owned()
        })
    );
}

#[test]
fn an_unnamed_model_and_an_unusable_address_are_said_as_they_are() {
    let report = |model: Option<&str>| AiHelpTestReport {
        answers: vec![AiHelpTestAnswer {
            asked: "asked".to_owned(),
            model: model.map(str::to_owned),
            elapsed_ms: 7,
        }],
        paid: false,
        local: false,
    };
    assert_eq!(copy::ai_help_test_result(&report(Some("served"))), "served, 7 ms");
    assert_eq!(copy::ai_help_test_result(&report(None)), "asked, 7 ms, unnamed");
    let problem = LocalAiHelpProblem { address: "one".to_owned(), reason: "refused".to_owned() };
    assert_eq!(
        copy::ai_help_search_lines(&["two".to_owned()], &[problem]),
        "one: refused. two: nothing is running there."
    );
}

#[test]
fn enter_in_the_address_field_dispatches_check_address() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    let (host, actions) = AiHelpHost::new(form, false);
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);
    click(window, AI_HELP_ADDRESS_ID.to_owned());
    support::redraw(window);
    window.simulate_keystrokes("enter");
    assert_eq!(actions.borrow().first(), Some(&AiHelpAction::CheckAddress));
    let checks =
        actions.borrow().iter().filter(|action| **action == AiHelpAction::CheckAddress).count();
    assert_eq!(checks, 1);
}

#[test]
fn model_discovery_keeps_the_menu_and_following_controls_in_place() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    let (host, actions) = AiHelpHost::new(form, false);
    let (host, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);
    let selector = select_trigger_selector(AI_HELP_SHARED_MODEL_MENU_ID);
    let menu = support::bounds(window, selector.clone()).expect("reserved model menu");
    let save = support::bounds(window, AI_HELP_SAVE_ID.to_owned()).expect("save button");
    click(window, selector.clone());
    assert_eq!(actions.borrow().len(), 0);
    host.update(window, |host, cx| {
        host.discovered_models = vec!["local model".to_owned()];
        cx.notify();
    });
    support::redraw(window);
    assert_eq!(support::bounds(window, selector.clone()).expect("enabled model menu"), menu);
    assert_eq!(support::bounds(window, AI_HELP_SAVE_ID.to_owned()).expect("save button"), save);
    click(window, selector);
    assert_eq!(
        actions.borrow().as_slice(),
        &[AiHelpAction::SetModelMenu(Some(gitvane_gpui::model::AiHelpFormField::SharedModel))]
    );
}

#[test]
fn account_models_have_no_discovery_menu() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Account);
    let (host, _) = AiHelpHost::new(form, false);
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);
    assert!(support::bounds(window, AI_HELP_SHARED_MODEL_ID.to_owned()).is_some());
    assert!(
        support::bounds(window, select_trigger_selector(AI_HELP_SHARED_MODEL_MENU_ID)).is_none()
    );
}

#[test]
fn consent_action_accessibility_name_identifies_the_repository() {
    let on_action: ActionHandler<AiHelpAction> = Rc::new(|_, _| {});
    let action = ai_help_consent_revoke(&consent("model-a", true), &on_action);
    assert!(Element::id(&action).is_some());
    assert_eq!(action.a11y_role(), Some(accesskit::Role::Button));
    let mut node = accesskit::Node::new(accesskit::Role::Button);
    action.write_a11y_info(&mut node);
    assert_eq!(
        node.label(),
        Some(
            "Forget AI help consent for /code/project with https://api.example.test/v1, model-a, work (commit messages from staged changes)"
        )
    );
}

#[test]
fn external_changes_use_reserved_space_and_leave_save_available() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, actions) = AiHelpHost::new(AiHelpForm::default(), true);
    let (host, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);
    let save = support::bounds(window, AI_HELP_SAVE_ID.to_owned()).expect("save button");
    host.update(window, |host, cx| {
        host.form.saved_changed = true;
        cx.notify();
    });
    support::redraw(window);
    assert_eq!(support::bounds(window, AI_HELP_SAVE_ID.to_owned()).expect("save button"), save);
    click(window, AI_HELP_SAVE_ID.to_owned());
    assert_eq!(actions.borrow().as_slice(), &[AiHelpAction::Save]);
}

#[test]
fn off_can_be_saved_when_the_settings_could_not_be_read_but_not_while_they_load() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (mut host, actions) = AiHelpHost::new(AiHelpForm::default(), true);
    host.load = AiHelpLoad::Loading;
    let (host, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);
    assert!(support::bounds(window, AI_HELP_SAVE_ID.to_owned()).is_none());
    click(window, select_trigger_selector(AI_HELP_SERVICE_MENU_ID));
    assert!(actions.borrow().is_empty());
    let service = support::bounds(window, select_trigger_selector(AI_HELP_SERVICE_MENU_ID));
    host.update(window, |host, cx| {
        host.load = AiHelpLoad::Failed;
        cx.notify();
    });
    support::redraw(window);
    assert_eq!(support::bounds(window, select_trigger_selector(AI_HELP_SERVICE_MENU_ID)), service);
    click(window, AI_HELP_SAVE_ID.to_owned());
    assert_eq!(actions.borrow().as_slice(), &[AiHelpAction::Save]);
}
