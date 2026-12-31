use gitvane_gpui::model::RepositoryKind;
use std::rc::Rc;

use gitvane_gpui::atoms::ActionHandler;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    SETTINGS_TREE_SELECTOR, managed_page_id, management_tab_id, repo_settings_tab_id,
};
use gitvane_gpui::model::{ManagedPage, ManagementTab, RepositorySettingsTab};
use gitvane_gpui::organisms::{
    ManagementPage, SettingsTreeHead, manage_modal, repository_settings_panel, settings_tree,
};
use gpui::prelude::*;
use gpui::{AnyElement, Context, FocusHandle, Render, TestAppContext, Window, div, px, size};

use crate::support::{bounds, redraw};

const WIDTH_PX: f32 = 1200.0;
const HEIGHT_PX: f32 = 200.0;
const SURFACES: [Surface; 3] = [Surface::Settings, Surface::Repository, Surface::Management];

#[derive(Clone, Copy, Debug)]
enum Surface {
    Settings,
    Repository,
    Management,
}

fn ignored<A: 'static>() -> ActionHandler<A> {
    Rc::new(|_, _| {})
}

struct Navigation(Option<Surface>, FocusHandle);

impl Render for Navigation {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some(surface) = self.0 else { return div() };
        let content: AnyElement = match surface {
            Surface::Settings => settings_tree(
                SettingsTreeHead { scope: None, search: div().into_any_element() },
                &[],
                None,
                &ignored(),
                &ManagedPage::ALL,
                Some(ManagedPage::About),
                &ignored(),
            )
            .into_any_element(),
            Surface::Repository => repository_settings_panel(
                (
                    RepositorySettingsTab::ALL[RepositorySettingsTab::ALL.len() - 1],
                    RepositoryKind::Git,
                ),
                None,
                None,
                None,
                None,
                &ignored(),
            )
            .into_any_element(),
            Surface::Management => manage_modal(
                ManagementTab::ALL[ManagementTab::ALL.len() - 1],
                Vec::new(),
                ManagementPage { toolbar: div(), body: div(), footer: div() },
                &self.1,
                &ignored(),
                |_, _, _| {},
            ),
        };
        div().flex().w(px(WIDTH_PX)).h(px(HEIGHT_PX)).child(content)
    }
}

fn last_row(surface: Surface) -> String {
    match surface {
        Surface::Settings => managed_page_id(&copy::page_label(ManagedPage::About)),
        Surface::Repository => repo_settings_tab_id(
            RepositorySettingsTab::ALL[RepositorySettingsTab::ALL.len() - 1].slug(),
        ),
        Surface::Management => {
            management_tab_id(ManagementTab::ALL[ManagementTab::ALL.len() - 1].slug())
        }
    }
    .to_string()
}

#[test]
fn the_shown_last_entry_is_scrolled_into_a_short_settings_navigation() {
    for surface in SURFACES {
        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);
        let (view, window) = cx.add_window_view(|_, cx| Navigation(None, cx.focus_handle()));
        window.simulate_resize(size(px(WIDTH_PX), px(HEIGHT_PX)));
        view.update(window, |view, cx| {
            view.0 = Some(surface);
            cx.notify();
        });
        window.run_until_parked();
        let next_frames = window.update(|window, cx| window.simulate_next_frame(cx));
        assert!(next_frames > 0, "{surface:?}: no frame follows the first one");
        redraw(window);
        let tree = bounds(window, SETTINGS_TREE_SELECTOR.to_owned()).expect("navigation");
        let row = bounds(window, last_row(surface)).expect("last entry");
        assert!(
            row.top() >= tree.top() && row.bottom() <= tree.bottom().min(px(HEIGHT_PX)),
            "{surface:?}: {row:?} outside {tree:?}"
        );
    }
}
