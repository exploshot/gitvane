use gpui::Svg;

use super::badge::BadgeTone;
use super::icon::{IconName, IconSize, icon_sized};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusKind {
    Success,
    Failure,
    Running,
    Pending,
    Neutral,
    Attention,
}

impl StatusKind {
    pub const fn of_tone(tone: BadgeTone) -> Self {
        match tone {
            BadgeTone::Success => Self::Success,
            BadgeTone::Danger | BadgeTone::Critical => Self::Failure,
            BadgeTone::Info | BadgeTone::Accent => Self::Running,
            BadgeTone::Warning => Self::Attention,
            BadgeTone::Neutral | BadgeTone::Teal | BadgeTone::Pink | BadgeTone::Quiet => {
                Self::Neutral
            }
        }
    }

    pub const fn icon_name(self) -> IconName {
        match self {
            Self::Success => IconName::CircleCheck,
            Self::Failure => IconName::CircleX,
            Self::Running => IconName::LoaderCircle,
            Self::Pending => IconName::Clock,
            Self::Neutral => IconName::CircleDot,
            Self::Attention => IconName::TriangleAlert,
        }
    }
}

pub fn status_icon(kind: StatusKind, color: u32) -> Svg {
    icon_sized(kind.icon_name(), IconSize::Status, color)
}
