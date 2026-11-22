use std::collections::HashSet;

use gitvane_gpui::atoms::{IconAssets, IconName, IconSize, ref_glyph};
use gitvane_gpui::model::RefRowKind;
use gitvane_gpui::theme;
use gpui::AssetSource;

const VUE_ICON_COUNT: usize = 59;
const FIRST_SIZE_PX: f32 = 10.0;

const REF_KINDS: [RefRowKind; 8] = [
    RefRowKind::LocalBranch,
    RefRowKind::RemoteBranch,
    RefRowKind::Tag,
    RefRowKind::Stash,
    RefRowKind::Worktree,
    RefRowKind::Submodule,
    RefRowKind::Subtree,
    RefRowKind::HostNote,
];

const VUE_ICONS: [IconName; VUE_ICON_COUNT] = [
    IconName::Archive,
    IconName::Bot,
    IconName::Check,
    IconName::CheckCheck,
    IconName::ChevronDown,
    IconName::ChevronLeft,
    IconName::ChevronRight,
    IconName::ChevronUp,
    IconName::ChevronsLeft,
    IconName::ChevronsRight,
    IconName::CircleDot,
    IconName::CircleX,
    IconName::Clock,
    IconName::Copy,
    IconName::Database,
    IconName::Download,
    IconName::Ellipsis,
    IconName::ExternalLink,
    IconName::Eye,
    IconName::EyeOff,
    IconName::File,
    IconName::FileDiff,
    IconName::FileMinus,
    IconName::FilePlus,
    IconName::FileSymlink,
    IconName::Folder,
    IconName::FolderDown,
    IconName::FolderGit2,
    IconName::FolderTree,
    IconName::GitBranch,
    IconName::GitCompareArrows,
    IconName::GitMerge,
    IconName::GitPullRequest,
    IconName::Globe,
    IconName::GripVertical,
    IconName::Info,
    IconName::KeyRound,
    IconName::Keyboard,
    IconName::Layers,
    IconName::ListFilter,
    IconName::ListOrdered,
    IconName::Loader,
    IconName::Maximize2,
    IconName::MessageSquare,
    IconName::MessageSquarePlus,
    IconName::Minimize2,
    IconName::Palette,
    IconName::PanelRightClose,
    IconName::PanelRightOpen,
    IconName::Pencil,
    IconName::Pin,
    IconName::Plus,
    IconName::Redo2,
    IconName::RefreshCw,
    IconName::ScanSearch,
    IconName::Search,
    IconName::Server,
    IconName::Settings,
    IconName::Shield,
];

fn loads(name: IconName) -> bool {
    matches!(IconAssets.load(&name.path()), Ok(Some(bytes)) if !bytes.is_empty())
}

#[test]
fn every_vue_icon_is_embedded_and_loadable() {
    let distinct: HashSet<IconName> = VUE_ICONS.into_iter().collect();
    assert_eq!(distinct.len(), VUE_ICON_COUNT);
    let unloadable: Vec<IconName> = VUE_ICONS.into_iter().filter(|name| !loads(*name)).collect();
    assert!(unloadable.is_empty(), "{unloadable:?}");
}

#[test]
fn icon_sizes_follow_the_vue_scale() {
    assert_eq!(IconSize::ALL.len(), 11);
    for (step, size) in IconSize::ALL.into_iter().enumerate() {
        assert_eq!(size.px(), FIRST_SIZE_PX + step as f32);
    }
    assert_eq!(IconSize::Nav.px(), theme::ICON_SIZE_PX);
}

#[test]
fn every_ref_kind_has_a_loadable_glyph() {
    let glyphs: HashSet<IconName> = REF_KINDS.into_iter().map(ref_glyph).collect();
    assert!(glyphs.len() >= 6, "{glyphs:?}");
    assert!(glyphs.iter().all(|name| loads(*name)));
    assert_eq!(ref_glyph(RefRowKind::Tag), IconName::Tag);
    assert_eq!(ref_glyph(RefRowKind::Stash), IconName::Archive);
    assert_eq!(ref_glyph(RefRowKind::Worktree), IconName::FolderTree);
    assert_eq!(ref_glyph(RefRowKind::RemoteBranch), IconName::Server);
}

#[test]
fn the_window_control_glyphs_are_loadable_and_distinct() {
    let glyphs = [IconName::Minus, IconName::Square, IconName::Copy, IconName::X];
    let distinct: HashSet<IconName> = glyphs.into_iter().collect();
    assert_eq!(distinct.len(), glyphs.len());
    let unloadable: Vec<IconName> = glyphs.into_iter().filter(|name| !loads(*name)).collect();
    assert!(unloadable.is_empty(), "{unloadable:?}");
}

#[test]
fn the_diff_toolbar_glyphs_are_loadable_and_distinct() {
    let glyphs = [
        IconName::Rows2,
        IconName::Columns2,
        IconName::ChevronsUp,
        IconName::ChevronUp,
        IconName::ChevronDown,
        IconName::Maximize2,
        IconName::Minimize2,
        IconName::X,
    ];
    let distinct: HashSet<IconName> = glyphs.into_iter().collect();
    assert_eq!(distinct.len(), glyphs.len());
    let unloadable: Vec<IconName> = glyphs.into_iter().filter(|name| !loads(*name)).collect();
    assert!(unloadable.is_empty(), "{unloadable:?}");
}
