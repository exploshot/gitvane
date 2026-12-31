use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, WebviewWireRejection};

use crate::limits::{MAX_KEYVAL, MAX_POINTER_COORDINATE, MAX_PRESS_COUNT};

fn out_of_range() -> Error {
    Error::WebviewWire { reason: WebviewWireRejection::InputOutOfRange }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageModifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
struct RawPagePoint {
    x: f64,
    y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawPagePoint")]
pub struct PagePoint {
    x: f64,
    y: f64,
}

impl PagePoint {
    pub fn checked(x: f64, y: f64) -> Result<Self> {
        let bounded = |value: f64| value.is_finite() && value.abs() <= MAX_POINTER_COORDINATE;
        if bounded(x) && bounded(y) { Ok(Self { x, y }) } else { Err(out_of_range()) }
    }

    pub fn x(&self) -> f64 {
        self.x
    }

    pub fn y(&self) -> f64 {
        self.y
    }
}

impl TryFrom<RawPagePoint> for PagePoint {
    type Error = Error;

    fn try_from(raw: RawPagePoint) -> Result<Self> {
        Self::checked(raw.x, raw.y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
struct RawPageScrollDelta {
    x: f64,
    y: f64,
    precise: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawPageScrollDelta")]
pub struct PageScrollDelta {
    x: f64,
    y: f64,
    precise: bool,
}

impl PageScrollDelta {
    pub fn checked(x: f64, y: f64, precise: bool) -> Result<Self> {
        let bounded = |value: f64| value.is_finite() && value.abs() <= MAX_POINTER_COORDINATE;
        if bounded(x) && bounded(y) { Ok(Self { x, y, precise }) } else { Err(out_of_range()) }
    }

    pub fn x(&self) -> f64 {
        self.x
    }

    pub fn y(&self) -> f64 {
        self.y
    }

    pub fn is_precise(&self) -> bool {
        self.precise
    }
}

impl TryFrom<RawPageScrollDelta> for PageScrollDelta {
    type Error = Error;

    fn try_from(raw: RawPageScrollDelta) -> Result<Self> {
        Self::checked(raw.x, raw.y, raw.precise)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32")]
pub struct PressCount(u32);

impl PressCount {
    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for PressCount {
    type Error = Error;

    fn try_from(count: u32) -> Result<Self> {
        if (1..=MAX_PRESS_COUNT).contains(&count) { Ok(Self(count)) } else { Err(out_of_range()) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32")]
pub struct KeyValue(u32);

impl KeyValue {
    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for KeyValue {
    type Error = Error;

    fn try_from(value: u32) -> Result<Self> {
        if value <= MAX_KEYVAL { Ok(Self(value)) } else { Err(out_of_range()) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageCursor {
    Default,
    Pointer,
    Text,
}
