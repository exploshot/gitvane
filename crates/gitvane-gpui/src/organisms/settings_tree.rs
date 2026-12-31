use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, IntoElement, Role, SharedString, Stateful, div, px, rgb};
use shared_types::settings_schema::{SettingCategory, SettingGroup};

use crate::atoms::{
    ActionHandler, ClickHandler, IconName, IconSize, action_press, control, icon_sized,
    selected_row,
};
use crate::copy;
use crate::element_ids::{
    SETTINGS_EMPTY_SELECTOR, SETTINGS_NAV_LIST_ID, SETTINGS_SEARCH_ID, SETTINGS_TREE_SELECTOR,
    managed_page_id, settings_category_id,
};
use crate::model::{ManagedPage, category_group, page_group};
use crate::molecules::{empty_state, fill_list, group_heading};
use crate::theme::{self, ThemeStyle};

fn category_icon(category: SettingCategory) -> IconName {
    match category {
        SettingCategory::General => IconName::Settings,
        SettingCategory::Appearance => IconName::Palette,
        SettingCategory::Git => IconName::GitMerge,
        SettingCategory::PullRequests => IconName::GitPullRequest,
        SettingCategory::Review => IconName::ScanSearch,
        SettingCategory::Dependencies => IconName::Tag,
        SettingCategory::Performance => IconName::Clock,
        SettingCategory::Keyboard => IconName::Keyboard,
        SettingCategory::Agents => IconName::Bot,
        SettingCategory::Sandboxing => IconName::Shield,
        SettingCategory::Worktrees => IconName::FolderTree,
        SettingCategory::Notifications => IconName::Bell,
    }
}

fn page_icon(page: ManagedPage) -> IconName {
    match page {
        ManagedPage::GitAccounts => IconName::Globe,
        ManagedPage::TeamSpace => IconName::KeyRound,
        ManagedPage::ModelProviders => IconName::Layers,
        ManagedPage::AiHelp => IconName::Sparkles,
        ManagedPage::GuestImage => IconName::Server,
        ManagedPage::UserLayers => IconName::FolderDown,
        ManagedPage::EngineRemotes => IconName::GitBranch,
        ManagedPage::RepositoryAccess => IconName::KeyRound,
        ManagedPage::Companion => IconName::Eye,
        ManagedPage::About => IconName::Database,
    }
}

pub fn settings_tree_row(
    id: SharedString,
    label: &'static str,
    active: bool,
    icon: Option<IconName>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let row = layout::inline(layout::NORMAL)
        .px(px(theme::SPACE_16_PX))
        .py_1()
        .radius_md()
        .type_primary()
        .relative()
        .children(icon.map(|name| icon_sized(name, IconSize::Control, theme::palette().text_muted)))
        .child(div().min_w_0().truncate().child(label));
    let selector = id.to_string();
    control(
        selected_row(row, active).debug_selector(move || selector),
        id,
        Role::Tab,
        label,
        on_click,
    )
}

pub fn settings_tree_frame() -> Div {
    layout::column(layout::NORMAL)
        .debug_selector(|| SETTINGS_TREE_SELECTOR.to_owned())
        .w(px(theme::PANE_NAV_DEFAULT_PX))
        .p_3()
        .h_full()
        .min_h_0()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
}

pub struct SettingsTreeHead {
    pub scope: Option<AnyElement>,
    pub search: AnyElement,
}

pub fn settings_nav_list(
    groups: impl IntoIterator<Item = (&'static str, Vec<(bool, AnyElement)>)>,
) -> AnyElement {
    let mut listed = Vec::new();
    let mut shown = None;
    for (caption, rows) in groups {
        let heading = group_heading(caption, None);
        listed.push(match listed.is_empty() {
            true => heading.into_any_element(),
            false => div().pt(layout::COMPACT).child(heading).into_any_element(),
        });
        for (active, row) in rows {
            shown = shown.or(active.then_some(listed.len()));
            listed.push(row);
        }
    }
    fill_list(SETTINGS_NAV_LIST_ID, listed, shown)
}

pub fn settings_tree(
    head: SettingsTreeHead,
    entries: &[SettingCategory],
    selected: Option<SettingCategory>,
    on_select: &ActionHandler<SettingCategory>,
    pages: &[ManagedPage],
    managed: Option<ManagedPage>,
    on_managed: &ActionHandler<ManagedPage>,
) -> Div {
    let group = |group: SettingGroup| {
        let categories =
            entries.iter().copied().filter(move |category| category_group(*category) == group).map(
                |category| {
                    let label = copy::category_label(category).as_str();
                    let active = managed.is_none() && Some(category) == selected;
                    let row = settings_tree_row(
                        settings_category_id(label),
                        label,
                        active,
                        Some(category_icon(category)),
                        action_press(on_select, category),
                    );
                    (active, row.into_any_element())
                },
            );
        let managed_rows =
            pages.iter().copied().filter(move |page| page_group(*page) == group).map(|page| {
                let label = copy::page_label(page).as_str();
                let active = managed == Some(page);
                let row = settings_tree_row(
                    managed_page_id(label),
                    label,
                    active,
                    Some(page_icon(page)),
                    action_press(on_managed, page),
                );
                (active, row.into_any_element())
            });
        let categories: Vec<(bool, AnyElement)> = categories.collect();
        let managed_rows: Vec<(bool, AnyElement)> = managed_rows.collect();
        let rows = if group == SettingGroup::Git {
            managed_rows.into_iter().chain(categories).collect::<Vec<_>>()
        } else {
            categories.into_iter().chain(managed_rows).collect::<Vec<_>>()
        };
        (!rows.is_empty()).then(|| (copy::group_label(group), rows))
    };
    let unmatched = entries.is_empty() && pages.is_empty();
    settings_tree_frame()
        .children(head.scope)
        .child(div().debug_selector(|| SETTINGS_SEARCH_ID.to_owned()).child(head.search))
        .children(
            (!unmatched)
                .then(|| settings_nav_list(SettingGroup::ALL.into_iter().filter_map(group))),
        )
        .children(
            unmatched
                .then(|| empty_state(copy::SETTINGS_NO_MATCHES, None, SETTINGS_EMPTY_SELECTOR)),
        )
}
