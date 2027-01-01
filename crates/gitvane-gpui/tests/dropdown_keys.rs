use std::cell::RefCell;
use std::rc::Rc;

use crate::support;
use gitvane_gpui::atoms::{ActionHandler, press, pressable};
use gitvane_gpui::model::MenuHighlight;
use gitvane_gpui::molecules::{
    DropdownAlign, PickerRow, choice_list, dropdown_host, menu_row, open_on_arrows, picker_dropdown,
};
use gpui::prelude::*;
use gpui::{
    Context, KeyUpEvent, Keystroke, Modifiers, SharedString, TestAppContext, VisualTestContext,
    Window, div, px,
};

const TRIGGER: &str = "keys-trigger";
const LONG_LIST: usize = 100;

#[derive(Clone, Copy)]
enum Action {
    Open(bool),
    Pick(usize),
}

struct KeysHost {
    open: bool,
    long: bool,
    picked: Rc<RefCell<Vec<usize>>>,
    leaked: Rc<RefCell<Vec<String>>>,
}

impl Render for KeysHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let on_action: ActionHandler<Action> = Rc::new(move |action, cx| {
            entity.update(cx, |host, cx| {
                match action {
                    Action::Open(open) => host.open = open,
                    Action::Pick(index) => {
                        host.picked.borrow_mut().push(index);
                        host.open = false;
                    }
                }
                cx.notify();
            })
        });
        let (open, close, opened) =
            (Rc::clone(&on_action), Rc::clone(&on_action), Rc::clone(&on_action));
        let trigger = pressable(
            div().debug_selector(|| TRIGGER.to_owned()).w(px(100.)).h(px(24.)),
            TRIGGER,
            press(move |_, _, cx| open(Action::Open(true), cx)),
        );
        let trigger =
            open_on_arrows(trigger, self.open, move |_, _, cx| opened(Action::Open(true), cx));
        let panel = self.open.then(|| {
            if self.long {
                let choices = (0..LONG_LIST)
                    .map(|index| (SharedString::from(index.to_string()), Action::Pick(index)))
                    .collect();
                return choice_list("keys-list", choices, &on_action);
            }
            let rows = (0..3).map(|index| {
                let pick = Rc::clone(&on_action);
                menu_row(
                    ("keys-row", index),
                    index.to_string(),
                    false,
                    press(move |_, _, cx| pick(Action::Pick(index), cx)),
                )
            });
            div().children(rows).into_any_element()
        });
        let leaked = Rc::clone(&self.leaked);
        let behind = div()
            .size_full()
            .on_key_down(move |event, _, _| leaked.borrow_mut().push(event.keystroke.key.clone()));
        behind.child(dropdown_host(
            "keys-host",
            trigger,
            panel,
            200.,
            DropdownAlign::Start,
            move |_, _, cx| close(Action::Open(false), cx),
        ))
    }
}

fn mount(cx: &mut TestAppContext, long: bool) -> (gpui::Entity<KeysHost>, &mut VisualTestContext) {
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(|_, _| KeysHost {
        open: false,
        long,
        picked: Rc::default(),
        leaked: Rc::default(),
    });
    support::redraw(window);
    let trigger = support::bounds(window, TRIGGER.to_owned()).expect("trigger");
    window.simulate_click(trigger.center(), Modifiers::default());
    support::redraw(window);
    (host, window)
}

fn key(window: &mut VisualTestContext, name: &'static str) {
    window.simulate_keystrokes(name);
    window.simulate_event(KeyUpEvent { keystroke: Keystroke::parse(name).expect("keystroke") });
    support::redraw(window);
}

fn picked(host: &gpui::Entity<KeysHost>, window: &mut VisualTestContext) -> Vec<usize> {
    host.read_with(window, |host, _| host.picked.borrow().clone())
}

#[gpui::test]
fn arrows_home_and_end_move_in_the_panel_and_enter_picks(cx: &mut TestAppContext) {
    let (host, window) = mount(cx, false);
    for (keys, expected) in [
        (&["down", "down"][..], 1),
        (&["down", "up"][..], 2),
        (&["end"][..], 2),
        (&["end", "home"][..], 0),
    ] {
        for name in keys {
            key(window, name);
        }
        key(window, "enter");
        assert_eq!(picked(&host, window).last(), Some(&expected), "{keys:?}");
        key(window, "down");
        assert!(host.read_with(window, |host, _| host.open), "focus stays usable after {keys:?}");
    }
}

#[gpui::test]
fn escape_closes_the_panel_and_returns_focus_to_the_trigger(cx: &mut TestAppContext) {
    let (host, window) = mount(cx, false);
    key(window, "down");
    key(window, "escape");
    assert!(!host.read_with(window, |host, _| host.open));
    key(window, "down");
    assert!(host.read_with(window, |host, _| host.open));
}

#[gpui::test]
fn a_long_list_scrolls_to_the_row_the_keys_reach(cx: &mut TestAppContext) {
    let (host, window) = mount(cx, true);
    key(window, "down");
    key(window, "end");
    key(window, "enter");
    assert_eq!(picked(&host, window), vec![LONG_LIST - 1]);
}

#[gpui::test]
fn keys_the_panel_handles_do_not_reach_the_list_behind(cx: &mut TestAppContext) {
    for long in [false, true] {
        let (host, window) = mount(cx, long);
        for pick in ["enter", "space"] {
            key(window, "down");
            key(window, pick);
            assert!(!host.read_with(window, |host, _| host.open), "{pick} picks");
            key(window, "down");
            assert!(host.read_with(window, |host, _| host.open), "{pick} returns the focus");
        }
        assert_eq!(picked(&host, window).len(), 2);
        assert_eq!(host.read_with(window, |host, _| host.leaked.borrow().clone()), [""; 0]);
    }
}

struct PickerHost {
    open: bool,
    picked: Vec<usize>,
}

impl Render for PickerHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let opener = entity.clone();
        let on_open: ActionHandler<bool> = Rc::new(move |open, cx| {
            opener.update(cx, |host, cx| {
                host.open = open;
                cx.notify();
            })
        });
        let on_pick: ActionHandler<usize> = Rc::new(move |index, cx| {
            entity.update(cx, |host, cx| {
                host.picked.push(index);
                host.open = false;
                cx.notify();
            })
        });
        let rows: Option<Vec<PickerRow>> = self.open.then(|| {
            ["picker-main", "picker-topic"]
                .map(|name| PickerRow { id: name.into(), label: name.into(), refused: None })
                .into()
        });
        div().size_full().child(picker_dropdown(
            "picker".into(),
            "Base".into(),
            rows,
            &on_open,
            &on_pick,
        ))
    }
}

#[gpui::test]
fn the_picker_opens_on_its_button_and_reports_the_row_picked(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(|_, _| PickerHost { open: false, picked: Vec::new() });
    for target in ["picker", "picker-topic"] {
        support::redraw(window);
        let bounds = support::bounds(window, target.to_owned()).expect(target);
        window.simulate_click(bounds.center(), Modifiers::default());
    }
    support::redraw(window);
    assert_eq!(host.read_with(window, |host, _| host.picked.clone()), [1]);
    assert!(support::bounds(window, "picker-main".to_owned()).is_none());
}

#[test]
fn a_typed_letter_jumps_to_the_next_row_starting_with_it() {
    let labels = ["main", "feature", "maintenance"];
    let mut cursor = MenuHighlight::default();
    cursor.seed(&[true; 3]);
    assert_eq!(cursor.jump('M', &labels), Some(2));
    assert_eq!(cursor.jump('m', &labels), Some(0));
    assert_eq!(cursor.jump('z', &labels), None);
    assert_eq!(cursor.index(), Some(0));
}
