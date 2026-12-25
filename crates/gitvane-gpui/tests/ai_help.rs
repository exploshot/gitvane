use std::cell::RefCell;
use std::rc::Rc;

use gitvane_core::ai_help::AiHelpConsentRecord;
use gitvane_gpui::atoms::ActionHandler;
use gitvane_gpui::element_ids::{
    AI_HELP_ADDRESS_ID, AI_HELP_FIND_ID, AI_HELP_SAVE_ID, AI_HELP_SHARED_MODEL_ID,
    ai_help_consent_revoke_id,
};
use gitvane_gpui::model::{AiHelpAction, AiHelpForm, AiHelpServiceChoice};
use gitvane_gpui::organisms::{AiHelpView, ai_help_section};
use gpui::prelude::*;
use gpui::{Context, TestAppContext, Window, div, px};
use shared_types::account_registry::AccountProfile;

use crate::click_support::click;
use crate::support;

const AI_HELP_HOST_WIDTH_PX: f32 = 640.0;

struct AiHelpHost {
    form: AiHelpForm,
    consents: Vec<AiHelpConsentRecord>,
    dirty: bool,
    actions: Rc<RefCell<Vec<AiHelpAction>>>,
}

impl AiHelpHost {
    fn new(form: AiHelpForm, dirty: bool) -> (Self, Rc<RefCell<Vec<AiHelpAction>>>) {
        let actions = Rc::new(RefCell::new(Vec::new()));
        (Self { form, consents: Vec::new(), dirty, actions: Rc::clone(&actions) }, actions)
    }
}

impl Render for AiHelpHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let actions = Rc::clone(&self.actions);
        let on_action: ActionHandler<AiHelpAction> =
            Rc::new(move |action, _cx| actions.borrow_mut().push(action));
        let view = AiHelpView {
            form: &self.form,
            accounts: &[] as &[AccountProfile],
            accounts_loaded: true,
            discovered_models: &[],
            finding: false,
            testing: false,
            test_line: None,
            test_failed: false,
            consents: &self.consents,
            consents_loaded: true,
            dirty: self.dirty,
        };
        div().w(px(AI_HELP_HOST_WIDTH_PX)).child(ai_help_section(&view, &on_action))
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
fn clicking_revoke_dispatches_begin_revoke_for_that_repository() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let repository = "/home/dev/code/gitvane".to_owned();
    let (mut host, actions) = AiHelpHost::new(AiHelpForm::default(), false);
    host.consents = vec![AiHelpConsentRecord {
        repository_directory: repository.clone(),
        set_at_ms: 1,
        granted: false,
    }];
    let (_, window) = cx.add_window_view(|_, _| host);
    support::redraw(window);

    click(window, ai_help_consent_revoke_id(&repository).to_string());

    assert_eq!(actions.borrow().as_slice(), &[AiHelpAction::BeginRevoke(repository)]);
}
