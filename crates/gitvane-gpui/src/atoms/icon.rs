use gpui::prelude::*;
use gpui::{Svg, px, rgb, svg};
use shared_types::provider::ProviderKind;

use crate::copy;
use crate::element_ids::{ACCOUNT_SIGN_IN_GITHUB_ID, ACCOUNT_SIGN_IN_GITLAB_ID};
use crate::theme;
pub use gpui_kit_assets::IconName;

gpui_kit_assets::icon_assets!(pub IconAssets, [
    Archive, ArchiveRestore, Bot, Check, CheckCheck, ChevronDown, ChevronLeft, ChevronRight,
    ChevronUp, ChevronsLeft, ChevronsRight, ChevronsUp, CircleCheck, CircleDot, CircleX, Clock,
    Copy, Database, Download, Ellipsis, ExternalLink, Eye, EyeOff, File, FileDiff, FileMinus,
    FilePlus, FileSymlink, Folder, FolderDown, FolderGit2, FolderTree, GitBranch, GitCompareArrows,
    GitMerge, GitPullRequest, Github, Gitlab, Globe, GripVertical, House, Info, KeyRound, Keyboard,
    Layers, ListFilter, ListOrdered, Loader, LoaderCircle, Maximize2, MessageSquare,
    MessageSquarePlus, Minimize2, Minus, Palette, PanelRightClose, PanelRightOpen, Pencil, Pin,
    Plus, Redo2, RefreshCw, ScanSearch, Search, Server, Settings, Shield, Square, Tag, Trash,
    TriangleAlert, Undo2, Upload, X, ZoomIn, ZoomOut,
]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IconSize {
    Chip,
    Tiny,
    Branch,
    Status,
    Nav,
    Control,
    Default,
    Row,
    Card,
    Utility,
    Rail,
}

impl IconSize {
    pub const ALL: [Self; 11] = [
        Self::Chip,
        Self::Tiny,
        Self::Branch,
        Self::Status,
        Self::Nav,
        Self::Control,
        Self::Default,
        Self::Row,
        Self::Card,
        Self::Utility,
        Self::Rail,
    ];

    pub const fn px(self) -> f32 {
        match self {
            Self::Chip => theme::ICON_CHIP_PX,
            Self::Tiny => theme::ICON_TINY_PX,
            Self::Branch => theme::ICON_BRANCH_PX,
            Self::Status => theme::ICON_STATUS_PX,
            Self::Nav => theme::ICON_NAV_PX,
            Self::Control => theme::ICON_CONTROL_PX,
            Self::Default => theme::ICON_DEFAULT_PX,
            Self::Row => theme::ICON_ROW_PX,
            Self::Card => theme::ICON_CARD_PX,
            Self::Utility => theme::ICON_UTILITY_PX,
            Self::Rail => theme::ICON_RAIL_PX,
        }
    }
}

pub fn icon_sized(name: IconName, size: IconSize, color: u32) -> Svg {
    svg().path(name.path()).flex_none().size(px(size.px())).text_color(rgb(color))
}

pub const fn provider_descriptor(kind: ProviderKind) -> (IconName, &'static str, &'static str) {
    match kind {
        ProviderKind::GitHub => {
            (IconName::Github, copy::ACCOUNT_SIGN_IN_GITHUB, ACCOUNT_SIGN_IN_GITHUB_ID)
        }
        ProviderKind::GitLab => {
            (IconName::Gitlab, copy::ACCOUNT_SIGN_IN_GITLAB, ACCOUNT_SIGN_IN_GITLAB_ID)
        }
    }
}

pub fn provider_icon(kind: ProviderKind) -> Svg {
    icon_sized(provider_descriptor(kind).0, IconSize::Card, theme::palette().text)
}

pub fn icon(name: IconName, color: u32) -> Svg {
    icon_sized(name, IconSize::Nav, color)
}
