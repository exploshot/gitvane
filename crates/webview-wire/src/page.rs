use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, WebviewHelperFailure, WebviewWireRejection};

use crate::limits::{
    MAX_FRAME_HEIGHT, MAX_FRAME_WIDTH, MAX_PAGE_SCALE, MAX_ROUTE_BYTES, MIN_PAGE_SCALE, SCALE_UNIT,
};

const ROUTE_START: char = '/';

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PageRoute(String);

impl PageRoute {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PageRoute {
    type Error = Error;

    fn try_from(route: String) -> Result<Self> {
        let printable = route.chars().all(|character| character.is_ascii_graphic());
        if route.starts_with(ROUTE_START) && printable && route.len() <= MAX_ROUTE_BYTES {
            Ok(Self(route))
        } else {
            Err(Error::WebviewWire { reason: WebviewWireRejection::Malformed })
        }
    }
}

impl From<PageRoute> for String {
    fn from(route: PageRoute) -> Self {
        route.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
struct RawPageSize {
    width: u32,
    height: u32,
    scale: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawPageSize")]
pub struct PageSize {
    width: u32,
    height: u32,
    scale: u32,
}

impl PageSize {
    pub fn checked(width: u32, height: u32, scale: u32) -> Result<Self> {
        let fits = |length: u32, limit: u32| {
            let device = (u64::from(length) * u64::from(scale)).div_ceil(u64::from(SCALE_UNIT));
            length > 0 && device <= u64::from(limit)
        };
        if (MIN_PAGE_SCALE..=MAX_PAGE_SCALE).contains(&scale)
            && fits(width, MAX_FRAME_WIDTH)
            && fits(height, MAX_FRAME_HEIGHT)
        {
            Ok(Self { width, height, scale })
        } else {
            Err(Error::WebviewWire { reason: WebviewWireRejection::FrameSizeOverflow })
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn scale_factor(&self) -> f64 {
        f64::from(self.scale) / f64::from(SCALE_UNIT)
    }
}

impl TryFrom<RawPageSize> for PageSize {
    type Error = Error;

    fn try_from(raw: RawPageSize) -> Result<Self> {
        Self::checked(raw.width, raw.height, raw.scale)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageNavigation {
    Back,
    Forward,
    Reload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PageEvent {
    Started,
    // the app adopts this number and route instead of counting
    // its own paced notifications, which a batched interval can undercount.
    Document { number: u64, route: PageRoute },
    Routed { route: PageRoute },
    Finished,
    Failed,
    Refused,
    Crashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageUnavailable {
    Sandbox,
    Policy,
    LeftPreview,
}

impl PageUnavailable {
    pub fn reason_of(error: &Error) -> Option<Self> {
        match error {
            Error::WebviewHelper { reason: WebviewHelperFailure::SandboxUnavailable } => {
                Some(Self::Sandbox)
            }
            Error::WebviewHelper { reason: WebviewHelperFailure::RestrictionsUnavailable } => {
                Some(Self::Policy)
            }
            Error::WebviewHelper { reason: WebviewHelperFailure::LeftPreview } => {
                Some(Self::LeftPreview)
            }
            _ => None,
        }
    }
}

impl From<PageUnavailable> for Error {
    fn from(unavailable: PageUnavailable) -> Self {
        let reason = match unavailable {
            PageUnavailable::Sandbox => WebviewHelperFailure::SandboxUnavailable,
            PageUnavailable::Policy => WebviewHelperFailure::RestrictionsUnavailable,
            PageUnavailable::LeftPreview => WebviewHelperFailure::LeftPreview,
        };
        Self::WebviewHelper { reason }
    }
}
