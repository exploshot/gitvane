use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, IntoElement, div, px, rgb};
use shared_types::settings_schema::{SettingCategory, SettingGroup};

use crate::atoms::{
    ActionHandler, IconName, IconSize, action_press, icon_sized, pressable, selected_row,
};
use crate::copy;
use crate::element_ids::{
    SETTINGS_EMPTY_SELECTOR, SETTINGS_SEARCH_ID, SETTINGS_TREE_SELECTOR, managed_page_id,
    settings_category_id, settings_category_selector,
};
use crate::model::{ManagedPage, category_group, page_group};
use crate::molecules::{empty_state, group_heading};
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
        ManagedPage::Companion => IconName::Eye,
        ManagedPage::About => IconName::Database,
    }
}

pub fn settings_tree_row(label: &'static str, active: bool, icon: Option<IconName>) -> Div {
    let row = layout::inline(layout::NORMAL)
        .px(px(theme::SPACE_16_PX))
        .py_1()
        .radius_md()
        .type_primary()
        .relative()
        .children(icon.map(|name| icon_sized(name, IconSize::Control, theme::palette().text_muted)))
        .child(div().min_w_0().truncate().child(label));
    selected_row(row, active)
}

pub fn settings_tree_frame() -> Div {
    layout::column(layout::NORMAL)
        .debug_selector(|| SETTINGS_TREE_SELECTOR.to_owned())
        .w(px(theme::PANE_NAV_DEFAULT_PX))
        .p_3()
        .h_full()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
}

pub struct SettingsTreeHead {
    pub scope: Option<AnyElement>,
    pub search: AnyElement,
}

pub fn settings_nav_group(
    caption: &'static str,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    layout::column(layout::COMPACT).child(group_heading(caption, None)).children(rows)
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
                    let label = copy::category_label(category);
                    let active = managed.is_none() && Some(category) == selected;
                    pressable(
                        settings_tree_row(label, active, Some(category_icon(category)))
                            .debug_selector(|| settings_category_selector(label)),
                        settings_category_id(label),
                        action_press(on_select, category),
                    )
                    .into_any_element()
                },
            );
        let managed_rows =
            pages.iter().copied().filter(move |page| page_group(*page) == group).map(|page| {
                let label = copy::page_label(page);
                pressable(
                    settings_tree_row(label, managed == Some(page), Some(page_icon(page))),
                    managed_page_id(label),
                    action_press(on_managed, page),
                )
                .into_any_element()
            });
        let categories: Vec<AnyElement> = categories.collect();
        let managed_rows: Vec<AnyElement> = managed_rows.collect();
        let rows = if group == SettingGroup::Git {
            managed_rows.into_iter().chain(categories).collect::<Vec<_>>()
        } else {
            categories.into_iter().chain(managed_rows).collect::<Vec<_>>()
        };
        (!rows.is_empty()).then(|| settings_nav_group(copy::group_label(group), rows))
    };
    settings_tree_frame()
        .children(head.scope)
        .child(div().debug_selector(|| SETTINGS_SEARCH_ID.to_owned()).child(head.search))
        .children(SettingGroup::ALL.into_iter().filter_map(group))
        .children(
            (entries.is_empty() && pages.is_empty())
                .then(|| empty_state(copy::SETTINGS_NO_MATCHES, None, SETTINGS_EMPTY_SELECTOR)),
        )
}
